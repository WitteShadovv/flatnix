# 6. Host exposure

Part of [Security trade-offs](../security-tradeoffs.md), which explains
the fields of each entry.

## 6.1 Host theming

- **What.** With `hostTheming` (on by default) every app can read, at every
  launch:
  - the GTK themes and KDE colour schemes of the system and of your Nix
    profiles;
  - `$XDG_DATA_HOME/themes`, `~/.themes` and `~/.icons`;
  - your `gtk-3.0` and `gtk-4.0` configuration (without `bookmarks` and
    `servers`) and `kdeglobals`;
  - the configuration and theme directories named like the selected Qt
    plugins.

  Qt apps also load the platform-theme and style plugins your environment
  selects, as code from your Nix profiles' store paths, and only when they
  are linked against the app's qtbase. Flatpak shows none of this without a
  `--filesystem` grant.
- **Why.** Sandboxed apps then look like the rest of your desktop: they use
  its themes and toolkit settings.
- **Risk.** This is read-only exposure that Flatpak does not have. What is
  in those files (theme names, colours, Qt tool configuration, which may
  contain paths) is visible to every app. Qt apps run plugin code that your
  environment, not the app's package, selects. Entries outside the store
  are opened without following links and bound by file descriptor. Links
  are followed only into the store or your theme directories, and nothing
  in `$XDG_RUNTIME_DIR` is mounted. An app that can write these locations
  (a `home` or `xdg-config` grant) can already change what your
  unsandboxed GTK and Qt apps load. The theming mounts go below the
  resolved path of the app's own `~/.var/app/<appId>/config`, which the
  app can write: an app that replaces it with a link moves these
  read-only mounts to another place inside its own sandbox. That shows it
  nothing more: the content is the same theme configuration, and missing
  directories are created only inside the app's own data directory. An
  ephemeral run does not look at the real `~/.var/app/<appId>` at all.
- **Default.** On.
- **Who is affected.** Every app. The report lists the apps with host
  theming on and off.
- **How to decide.** Turn it off where an app should see nothing of your
  desktop configuration.
- **Recommended.** The default. Set `apps.<name>.hostTheming = false` for
  the apps you distrust most, or `hostTheming = false` for Flatpak's
  behaviour.
- **Evidence.** [Theming](../desktop-integration.md#theming);
  [architecture.md §6.13](../architecture.md#613-host-theming-optionshosttheming-).
  Checks: `vm-theming` (what the sandbox sees with theming on and off, the
  host's `~/.var/app` unchanged), `vm-theming-qt`, `vm-cli` (no host
  theming in CLI sandboxes).

## 6.2 `filesystems=host` and `host-root`

- **What.** As in Flatpak, `host` and `host-root` bind the host's `/` at
  `/run/host/root`, and `host` implies `host-root`. Your runtime directory
  is part of that tree, with every socket in it: the raw session bus (and
  through it `org.freedesktop.Flatpak`, which runs host commands, and
  `org.freedesktop.systemd1`), the compositor's Wayland socket without the
  security context, the compositor's IPC socket (`$SWAYSOCK`,
  `$NIRI_SOCKET`, Hyprland's), PipeWire and PulseAudio. flatnix masks
  only its own and Flatpak's bookkeeping directories there, and `/nix`.
  `:ro` does not help: `connect()` works on a read-only bind, so
  `host:ro` reaches the same sockets. A writable `host` also covers your
  home directory with its shell start-up files.
- **Why.** flatnix applies Flathub's grants as Flatpak does (4.2), and
  dropping these would break the file managers, IDEs and other tools that
  use them. It does not mask the sockets under `/run/host/root` either.
  A mask is a list of known socket names and misses the next service.
  A writable `host` can change `~/.bashrc` anyway. What is left is to
  say so.
- **Risk.** An app with one of these grants, read-only included, is not
  meaningfully sandboxed: it can run commands on the host through the
  session bus or a compositor's IPC socket.
- **Default.** Applied as Flathub declares them. The report marks every
  group that keeps `host` or `host-root` in any mode, from Flathub, from
  `nix-overrides` or from `apps.<name>.permissions`, with
  `CHECK: not meaningfully sandboxed: <grant> reaches the raw session bus
  and the compositor, PipeWire and PulseAudio sockets in your runtime
  directory, even read-only`, and tells you to remove a grant you added
  or to revoke Flathub's with `--nofilesystem=`. The manifest and
  `report.json` list them as `hostGrants`. Flathub's grants are also in
  `broadGrants` (4.2), and grants you add are also listed as
  runtime-directory grants (6.3); their row shows this one `CHECK` for
  them, not three.
- **Who is affected.** In the database snapshot, 434 apps have `host` on
  x86_64: 375 read-write and 59 read-only. On aarch64 one more app has
  `host:ro`. None has `host-root` directly. Find
  yours with the report's `CHECK: not meaningfully sandboxed` lines or
  `hostGrants` in `report.json`.
- **How to decide.** Ask whether you would run the app unsandboxed. If
  not, replace the grant with the directories it needs. `host:ro` is no
  safer narrowing for this purpose.
- **Recommended.** `apps.<name>.permissions = [ "--nofilesystem=host" "--filesystem=xdg-documents" ];`,
  with the directories the app needs in place of `xdg-documents`. Use
  `--nofilesystem=host-root` the same way for `host-root`. If the app also
  has a `home` grant, revoke it as well: `--nofilesystem=host` leaves it
  in place (4.2).
- **Evidence.** [`filesystems=host` and `host-root`](../flatpak-comparison.md#filesystemshost-and-host-root);
  [architecture.md §7](../architecture.md#7-parity-table-what-is-exact-and-what-is-different).
  The bind and its masks: `launcher/src/run/exports.rs` (`host_root`,
  unit test `host_root_masks_guarded_runtime_dirs`). Unit tests in
  `lib/tests/test_mkprofile.py` (`HostGrants`,
  `RuntimeDirGrants.test_host_grants`). Checks: `lib-tests` (the report of
  `gnome-text-editor`, whose Flathub entry has `host`) and
  `report-user-home-grants` (`host-root:ro` added by the configuration).

## 6.3 Grants you add: writable home and runtime-directory grants

- **What.** flatnix applies every grant you add. A writable grant into your
  home lets the app change files that unsandboxed programs load: scripts on
  `PATH`, plugins, extensions, configuration. A grant into
  `$XDG_RUNTIME_DIR` reaches host services' sockets, also when read-only,
  because `connect()` works on a read-only bind. A compositor's IPC socket
  (`$NIRI_SOCKET`, `$SWAYSOCK`, Hyprland's) can start programs outside any
  sandbox. Flathub's own narrow grants of such locations are applied too.
- **Why.** Your configuration is trusted.
- **Risk.** A way out of the sandbox, under Flatpak as under flatnix.
- **Default.** Applied. The report marks with a `CHECK` every writable home
  grant and every runtime-directory grant that your
  `apps.<name>.permissions` or `extraBinds` add (`userHomeGrants` and
  `runtimeDirGrants` in `report.json`). Absolute paths under `/home`,
  `/root` and `/var/home`, and `/var` itself, count as home grants,
  whoever's home they are in; `/homework` does not. `host` and `host-root` count as runtime-directory grants in
  any mode, because they carry the runtime directory under
  `/run/host/root` (6.2); their row shows the `CHECK: not meaningfully
  sandboxed` of 6.2 in place of the home and runtime-directory lines.
  `extraBinds` refuses the sources `/`, `/run` and `/run/user`: they hold
  the runtime directory with the bookkeeping directories that `host`
  masks and a bind does not. A compositor IPC socket (4.3) gets its own
  `CHECK: compositor IPC socket: runs programs outside any sandbox`.
  Flathub's own grants of compositor IPC sockets are dropped (4.3); its
  other narrow runtime-directory grants, such as `xdg-run/pipewire-0`, are
  applied without a mark.
- **Who is affected.** Configurations that add such grants.
- **How to decide.** Prefer read-only grants or the file chooser, and grant
  the narrowest directory. For the runtime directory, `:ro` changes
  nothing, and `host:ro` is no safe narrowing of `host` (6.2).
- **Recommended.** Never grant a directory an unsandboxed program loads
  code or settings from, or one on your `PATH`. Never grant a compositor
  IPC socket.
- **Evidence.** [Sharing data with unsandboxed programs](../configuration.md#sharing-data-with-unsandboxed-programs);
  [Gamescope](../apps.md#gamescope). Check: `report-user-home-grants`
  (absolute home paths, an `extraBinds` source under `/home`,
  `host-root:ro`, `xdg-run/hypr`). Unit tests in
  `lib/tests/test_mkprofile.py` (`UserHomeGrants`, `RuntimeDirGrants`,
  `HostGrants.test_report_user_added`; the refused `extraBinds` sources in
  `test_bind_and_fs_canonicalization`).

## 6.4 The document portal asks the installed Flatpak

- **What.** For FileChooser exports, xdg-desktop-portal asks the installed
  Flatpak with the same app ID for its file access, not flatnix. Without
  such a Flatpak, the `flatpak` shim answers `flatpak info --file-access`
  from the flatnix profile, when the shim is the `flatpak` the portal
  runs.
- **Why.** xdg-desktop-portal makes this check, not flatnix. The shim
  leaves an app ID that is also an installed Flatpak to the real flatpak,
  as it does for `flatpak run`.
- **Risk.** With a broader Flathub copy installed, the portal may return a
  host path that the flatnix sandbox cannot open. It never happens the
  other way round. When the shim answers, a wrong answer has the same
  effect at worst: the answer grants nothing, and it comes from the
  export code a launch uses (`run/info.rs`).
- **Default.** No switch.
- **Who is affected.** Only users with the same app installed as a Flatpak
  (4.5).
- **How to decide.** Install an app one way only.
- **Recommended.** One installation per app.
- **Evidence.** [The document portal asks the installed Flatpak](../flatpak-comparison.md#the-document-portal-asks-the-installed-flatpak).
  A positive answer only makes the portal return the host path instead of
  a document (`XDP:document-portal/document-portal.c`
  `app_has_file_access`). The shim's answer: `launcher/tests/shim_cli.rs`.
  Open item in [`TODO.md`](../../TODO.md): "Document portal file access".
