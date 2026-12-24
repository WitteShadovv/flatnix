# 4. Identity, permissions and data

Part of [Security trade-offs](../security-tradeoffs.md), which explains
the fields of each entry.

## 4.1 The Flathub database trust model

- **What.** Permissions come from `db/*.json`, a vendored snapshot of
  Flathub's built app metadata. It is scraped over HTTPS from
  `dl.flathub.org`: the OSTree summary (`summary.idx`, the per-arch
  subsummaries) and the AppStream catalogue. The scraper verifies the
  summary's OpenPGP signature against Flathub's key, pinned in the
  repository (`db/flathub.gpg`). A scheduled workflow refreshes the
  database weekly, cross-checks every added or changed app with Flatpak,
  and opens a pull request against `development`, which a person reviews
  and merges. Wrappers read the database at build time.
- **Why.** Nix builds the wrappers, so the permissions must be in the
  flake at build time. Flathub publishes them in bulk in its OSTree
  repository summary, and the scraper reads them from there
  ([`db/README.md`](../../db/README.md)).
- **Risk.**
  - Provenance of the permissions. The scraper verifies `summary.idx`
    against `summary.idx.sig` with `gpgv` and the pinned key, as OSTree
    does: it needs a good signature by that primary key or one of its
    subkeys, and stops on any signature that does not match (after
    downloading the pair again once). It refuses a summary signed earlier
    than the one the checked-in database came from, so an old signed
    summary cannot roll permissions back; for a database whose meta file
    predates the recorded signature, the bound is its generation time less
    three days. Each
    subsummary, which carries the per-app metadata, is checked against
    the sha256 in `summary.idx`. Every permission is therefore covered by
    Flathub's signature. A refresh that fails any of this writes nothing.
  - What the signature does not cover. The AppStream objects are not
    checksummed. They only feed the desktop-ID index, which maps a
    package's desktop and metainfo IDs to Flathub app IDs; a wrong mapping
    gives a package another app's entry. These rest on HTTPS to
    `dl.flathub.org` and on review: the refresh pull request lists every
    changed mapping.
  - Withheld updates. The rollback check cannot tell the newest summary
    from a later one that is not the newest: OSTree summaries carry no
    expiry. A server or network attacker can keep serving a validly
    signed summary from after the last refresh, and so hold back a
    narrowed permission or an end-of-life notice. The database stays at
    that state; it does not go back.
  - Trust in Flathub's key. A signature proves that Flathub published the
    data, not that the data is right. A compromised Flathub key or build
    infrastructure would sign whatever it publishes. The pin lives in the
    repository, so changing it is a reviewed change like any other.
  - The pinned copy of the key expires on 2027-06-14. From then on the
    weekly refresh fails and keeps the old database until a person
    updates the pin with Flathub's extended key; a new primary key or
    signing subkey fails it at once. The weekly workflow's `pinned-key`
    job fails from 60 days before the expiry, so the pin can be updated
    in time ([`db/README.md`](../../db/README.md#the-signing-key)).
  - The refresh reads every app that was added, or whose entry changed
    (any field, or the commit), a second time with `flatpak remote-info`
    (plus 15 fixed
    and 20 random apps), in a throwaway Flatpak installation that adds
    Flathub with the pinned key. Flatpak reads each app's commit object,
    not the summary's copy of its metadata, so this catches parser errors
    and a summary that differs from the commits; it relies on the same key.
    An app that Flathub updates between the scrape and the
    check cannot be compared and is reported, not failed. More than 2000
    changed app refs fail the refresh (`--validate-max`).
  - Flathub's permissions were written for the Flathub build, not for the
    nixpkgs build that flatnix sandboxes with them.
  - Flatpak binds an app ID to the remote that signed the app. flatnix
    cannot, so it adopts an ID from metainfo, desktop IDs or the alias
    table only when a second signal of the package corroborates it, and
    applies the broad grants only for a confirmed ID (4.4, 4.11).
  - Only Flathub's stable branch is covered, not flathub-beta.
- **Default.** The vendored snapshot of the flatnix revision you use
  (`security.flatnix.database`).
- **Who is affected.** Everybody: the snapshot decides the permissions of
  every matched app.
- **How to decide.** Review database changes like code, because they
  change permissions (4.8). Pin flatnix to a revision you have reviewed.
  The signature check tells you the data came from Flathub; only review
  tells you an app should get it. Treat a change of `db/flathub.gpg` as a
  change of trust: check the new key against a source other than
  `dl.flathub.org`.
- **Recommended.** Use the database of a flatnix revision you have
  reviewed. Refresh it yourself only with
  `nix run .#flathub-db-update -- db --validate`, which verifies the
  signature and cross-checks every changed app, and review the diff.
- **Evidence.** [`db/README.md`](../../db/README.md) (what is verified, the
  signing key and how to update the pin);
  [`db/scrape.py`](../../db/scrape.py) (`verify_signature`, `fetch_verified`,
  `check_not_older`, `key_expiry`, `load_subsummary`, `fetch_appstream`);
  [`db/changes.py`](../../db/changes.py) (the change set the pull request
  lists and `update.sh --validate` checks); `db/update.sh`;
  `db/tests/validate.py`; `.github/workflows/db-update.yml`.
  `db/tests/test_provenance.py` in the `db-units` check: with throwaway
  keys, a valid signature passes and a changed `summary.idx` (`BADSIG`,
  also after the second download), a missing signature, another key, an
  expired key, an older summary (also in `update.sh`'s `--prev-dir`, and
  against the generation time of a meta file without a signature) and a
  subsummary the signed index does not list write nothing; Flathub's real
  key verifies a real `summary.idx`; a key that expires within the
  warning period fails `--check-key-expiry`; the change set holds every
  added app and every app with a changed field or commit;
  `update.sh --validate` checks all of them in batches and refuses more
  than `--validate-max`; `validate.py` adds Flathub with the pinned key
  and fails a run with too many `STALE` apps. Checks: `db-units`,
  `db-consistency`.
  [Distribution and lifecycle](../flatpak-comparison.md#4-distribution-and-lifecycle)
  in the Flatpak comparison. Open item in [`TODO.md`](../../TODO.md): "Verify
  the AppStream objects".

## 4.2 Flathub's broad grants and `warnBroadGrants`

- **What.** flatnix applies Flathub's grants as Flatpak does, including
  `filesystems=home`, `host`, `host-os` and `host-root`, and grants of the
  whole `xdg-config` (`~/.config`), `xdg-data` (`~/.local/share`) or
  `~/.local`. In the database snapshot 1098 apps (about a quarter) have
  one of these. Two opt-in options help you find and stop them:
  `warnBroadGrants` (an evaluation warning) and `broadGrantsCheck`
  (a build-time check), with `apps.<name>.acknowledgedBroadGrants` to
  accept a grant you reviewed.
- **Why.** flatnix gives an app about the confinement it would have as
  the Flathub Flatpak, and these grants are part of it. Most apps use them
  to open arbitrary files.
- **Risk.** Every writable grant of this list lets the app change files
  that unsandboxed programs run. `home`, `host` and `host-root` reach
  shell start-up files, scripts on `PATH`, `~/.ssh` and git settings. The
  whole `xdg-config`, `xdg-data` or `~/.local` reaches autostart entries,
  systemd user units, D-Bus service files, `.desktop` files and
  `~/.local/bin`. That is equivalent to running code outside the sandbox,
  as under Flatpak (6.3). The host-escape filter (4.3) does not drop these
  grants: it drops a grant of one of those directories, not of the base
  directory that holds it. A read-only grant exposes every file in the
  tree, keys and tokens included, and a read-only `host` or `host-root`
  still reaches the sockets in your runtime directory (6.2). The app's
  sandbox is no stronger than those grants. Without
  `broadGrantsCheck`, an update that adds such a grant to an app you
  already use passes without stopping anything (4.8).
- **Default.** Applied when the app ID is confirmed: the user set it,
  or three signals of the package name the app (4.11). An app whose ID is
  not confirmed keeps its other Flathub grants without these, and its
  `--device=all` becomes `--device=dri`. The report lists each app that
  keeps one under `broadGrants`. It marks `host` and `host-root`, in any mode, with
  `CHECK: not meaningfully sandboxed` (6.2). It marks a writable `home`,
  `xdg-config`, `xdg-data`, `~/.config`, `~/.local` or `~/.local/share`
  with `NOTE: write access to your home ... can run code outside the
  sandbox (as under Flatpak)`, and the other broad grants (read-only ones,
  `host-os`) with `NOTE: broad Flathub filesystem grant`.
  `warnBroadGrants = false`: no evaluation warning.
  `broadGrantsCheck = "off"`: no build-time check.
- **Who is affected.** Users of those apps. With `broadGrantsCheck =
  "error"`, every configuration that installs one of them, until each
  grant is narrowed or acknowledged.
- **How to decide.** Read the report's `CHECK` and `NOTE` lines and the
  `broadGrants` list, and narrow the apps you do not trust. If you want every broad grant to
  be a decision you made, and you rebuild where you can read a build
  error, set `broadGrantsCheck = "error"`. It runs in the builder after the
  app ID is known, so it covers every wrapped app, also those whose ID
  comes from their metainfo, desktop file or binary name, which
  `warnBroadGrants` cannot see. An unacknowledged broad grant of the
  Flathub entry that survives your `apps.<name>.permissions` stops the
  build. The error names the package, the app ID, the grant, and the two
  lines that resolve it: the narrowing one and the acknowledging one. A
  grant you add yourself is not checked, nor is an app that passes
  through unwrapped. A read-only grant still counts. `"home"` acknowledges
  `home` in any mode; `"home:ro"` only the read-only grant, so an update
  that makes it writable stops the build again. Where nobody reads the
  build output, such as an unattended upgrade, a failed build keeps the
  old generation running, and you miss the update rather than the grant.
  The report shows each failing package as `error` with the build's
  message and keeps its groups, so its `NOTE`, `CHECK` lines and
  `broadGrants` entry stay listed. An acknowledgement names a Flathub
  filesystem key: `"xdg-config"` and `"~/.config"` are separate keys, as
  in Flatpak, and one does not cover or revoke the other.
- **Recommended.** Narrow an app by revoking each grant that its `CHECK`
  or `NOTE` line lists, by name, then add back the directories it needs:
  `apps.<name>.permissions = [ "--nofilesystem=home" "--filesystem=xdg-documents" ];`
  for `home`, `"--nofilesystem=host"` for `host`. Each grant is revoked on
  its own: `--nofilesystem=host` leaves a separate `home` grant in place.
  `--nofilesystem=host:reset` is the blunt option: it revokes every
  filesystem grant of the Flathub entry, narrow ones included (for
  example the `xdg-run/gvfs` sockets that GNOME Text Editor uses), so add
  back everything the app needs and check the report afterwards. Set
  `warnBroadGrants = true` to see the apps at every evaluation; it only
  knows app IDs fixed at evaluation time (an `apps.<name>.appId` or a
  curated alias). If you review your updates, set
  `broadGrantsCheck = "error"` and narrow or acknowledge each app it
  names, for example `apps.gimp.acknowledgedBroadGrants = [ "host" ];`.
  To narrow by rule instead of app by app, see 4.14.
- **Evidence.** [Threat model](../flatpak-comparison.md#threat-model);
  [Reading the report](../troubleshooting.md#reading-the-report). Checks:
  `eval-broad-grants` (the warning, revocation, acknowledgement, and the
  options reaching the wrapper spec; the default leaves it unchanged),
  `lib-tests` `broad-grants-check` (a real build of GNOME Text Editor,
  whose app ID the builder takes from its metainfo: unacknowledged it
  fails with both lines, acknowledged by app ID, narrowed or passed
  through it builds; the report keeps its groups next to the error).
  Unit tests in `lib/tests/test_mkprofile.py`:
  `test_broad_filesystem_grants` (`--nofilesystem=host` leaves `home`,
  `host:reset` drops every grant), `HostGrants` and `BroadGrantsCheck`.

## 4.3 Host-escape grants are not taken from Flathub

- **What.** flatnix drops a finite list of grants in the database that
  run code on the host; other grants that do so stay applied (see Risk):
  - talking to `org.freedesktop.Flatpak` (`flatpak-spawn --host`) or
    `org.freedesktop.systemd1`;
  - desktop-shell and compositor services;
  - file managers whose D-Bus API runs programs or copies and moves any
    file the user can write: Nautilus (`org.gnome.Nautilus`, its
    `FileOperations2`), Nemo (`org.Nemo`), Thunar (`org.xfce.Thunar`,
    `org.xfce.FileManager` with `Execute` and `Launch`);
  - terminals whose D-Bus API runs commands: GNOME Terminal, Konsole,
    Yakuake, Ptyxis, GNOME Console, xfce4-terminal, Guake, Tilix,
    Terminator (`net.tenshu.Terminator2`) and elementary Terminal
    (`io.elementary.terminal`), and the apps that embed Konsole's
    terminal part, whose sessions serve Konsole's `runCommand` on the
    app's own connection: Dolphin (`org.kde.dolphin`, its terminal
    panel) and Kate (`org.kde.kate`, its terminal plugin).
    A name also covers its instance names: KDBusService's `<name>-<pid>`,
    which is how Konsole, Dolphin and Kate register by default, and
    Terminator's per-display `<name><32 hex digits>` (the MD5 digest of
    the display name);
  - the unfiltered `session-bus` and `system-bus` sockets, and filesystem
    grants that reach the same sockets or the compositor's and the
    accessibility bus's directly, in any mode: `xdg-run/bus`,
    `xdg-run/wayland-*` and `xdg-run/at-spi`, also spelled
    `/run/user/<uid>/...`. They bypass the D-Bus proxy and the Wayland
    security context;
  - container and VM engine sockets;
  - compositor IPC sockets in any mode, read-only included, because
    `connect()` works on a read-only bind: Hyprland's
    (`xdg-run/hypr`), sway's (`xdg-run/sway-ipc.*`), niri's
    (`xdg-run/niri.*`) and i3's (`xdg-run/i3`), also spelled
    `/run/user/<uid>/...`. Each starts host programs on request;
  - write access to locations whose contents host programs run or load:
    autostart, systemd and D-Bus service directories, `~/.local/bin`,
    shell start-up files, browser native-messaging manifests, Steam's tree,
    the configuration of programs flatnix leaves unsandboxed that they run
    as code (editors and IDEs such as `~/.config/nvim`, `~/.vim`,
    `~/.emacs.d`, `~/.config/Code`, `~/.config/VSCodium`, `~/.config/zed`,
    `~/.config/helix`, `~/.config/sublime-text` and `~/.config/JetBrains`,
    terminals, multiplexers, file managers' custom actions, window
    managers and hotkey daemons), Python's user site-packages
    (`~/.local/lib`) and `~/.cargo`, Nix's configuration and user profiles
    (`~/.config/nix`, whose `nix.conf` every host nix command reads,
    `~/.config/nixpkgs`, `~/.config/home-manager`, `~/.nix-profile`,
    `~/.local/state/nix`, `~/.nix-defexpr`, `~/.nix-channels`,
    `~/.nixpkgs`), or a directory between one of them
    and its base directory, such as `xdg-config/systemd`. A grant of a
    whole base directory (`home`, `xdg-config`, `xdg-data`, `~/.local`) is
    kept and reported as a broad grant instead (4.2). The list, with the
    reason for each group, is `lib/data/host-exec-locations.json`;
  - write access to other apps' data directories: all of them
    (`~/.var/app` or `~/.var`), one whole (`~/.var/app/<id>`), or a path in
    one that is one of the locations above in that app's home
    (`config/` is its `xdg-config`, `data/` its `xdg-data`), for example
    Steam's client in `~/.var/app/com.valvesoftware.Steam/data/Steam` or
    a Flatpak Firefox profile in `~/.var/app/org.mozilla.firefox/.mozilla`.
    That app runs what is there with its own grants, and flatnix's Steam
    runs its client from Steam's data directory. A path below such a
    location that holds data, such as Steam's `steamapps` library, stays.
    Steam's client counts whole or by one of its own directories
    (`ubuntu12_32`, `ubuntu12_64`, `package`, `bin`, `steam.sh` and
    similar), wherever Steam's tree is;
  - write access to the private homes of flatnix's command-line sandboxes
    (`~/.var/cli`, one whole `~/.var/cli/<name>`, or a path in one that is
    one of the locations above in that home, such as
    `~/.var/cli/<name>/.bashrc`): the tool runs what is there with its own
    grants.

  A dropped bus-name wildcard that covers the tray names leaves them in
  place, at most at the wildcard's policy: `org.kde.*=own` becomes
  `org.kde.StatusNotifierWatcher=talk` and
  `org.kde.StatusNotifierItem-2-1` to `-2-4` `=own`; `org.kde.*=talk`
  becomes the watcher alone. Qt, KStatusNotifierItem, Chromium, Electron
  and Avalonia name a tray item `org.kde.StatusNotifierItem-<pid>-<n>`,
  `<n>` counting the process's tray items from 1, and the app runs as PID 2
  in its sandbox, as under Flatpak. The proxy matches a wildcard only at a
  dot, so `org.kde.StatusNotifierItem-*` cannot be granted and the names
  are listed one by one.

  `org.freedesktop.IBus` is not on the list: ibus-daemon owns it on the
  session bus only so that others can follow its lifetime, and serves
  its API, `RegisterComponent` included, on its own bus
  (`bus/server.c`).

  This is a denylist of known mechanisms, so it cannot be complete. Grants
  of the other names those desktop processes own on the same connection
  are narrowed at launch instead (4.9). Known writable grants it keeps
  without a flag, although a host program runs what is written there:
  - `xdg-config/cosmic`, which about 20 apps built on libcosmic grant
    because they keep their own settings in it. The COSMIC desktop runs
    custom keyboard shortcuts stored there. Dropping it would break those
    apps' settings;
  - the configuration of a few host tools that run commands from it:
    `~/.kube` (credential plugins), `~/.aws` (`credential_process`),
    `xdg-config/espanso`, Wine prefixes in `~/.wine` and `xdg-data/umu`,
    each granted by a handful of apps that manage it;
  - code other apps run from their data directories below the locations
    above, such as Lutris's and Bottles' runners, Heroic's tools, Steam's
    `compatibilitytools.d` and mpv's scripts;
  - Snap's per-app homes (`~/snap/<name>`), and any of these locations
    spelled as an absolute path in the home directory
    (`/home/<user>/.bashrc`). No app in the database uses either
    spelling for a location the list covers.
- **Why.** Each of these grants lets the app run code on the host, outside
  any sandbox, or in another app's sandbox with that app's grants. A package can claim a Flathub identity by naming its
  program after the entry's command (4.4), so whatever the database grants
  that identity would run on the host.
- **Risk.** Security: grants of other locations that a particular host
  program loads code from stay applied (4.2, 6.3), and so do `host` and
  `host-root`, which reach the raw session and system buses (6.2). Breakage: apps lose
  features the Flathub build has, for example browser integration of
  password managers and GNOME extension managers. Backup, cleanup and
  Flatpak management tools lose `~/.var/app`, so they cannot back up or
  restore Flatpak apps' data; Steam tools such as Protontricks and
  ProtonUp-Qt cannot install compatibility tools into Steam's data
  directory; theming tools cannot write to Flatpak browsers' profiles; a desktop
  settings backup tool cannot restore `~/.cinnamon` or `~/.xfce4`.
  A dropped grant is dropped whole: read access to the same path goes
  too. An app that granted its
  tray with `org.kde.*` keeps it only when the tray item comes from the
  app's first process and is among its first four. A tray item that
  another process registers, such as a helper the app starts, gets a
  different PID in its name and is refused. The kept names let the app
  pose as another sandboxed app's tray item of the same PID-based name;
  under Flatpak, `org.kde.*` allows the same.
- **Default.** Dropped. The wrapper's manifest
  (`nix-support/flatnix-manifest.json`) lists them as
  `escapeGrantsDropped`, and the report marks the app `CHECK`. The tray
  names kept are listed as `escapeTrayNamesKept`, with their own `CHECK`,
  and in the profile as `kept` of the wildcard's `match.dropped` entry.
- **Who is affected.** Counted on the database when the rules were added:
  82 apps lose a grant to the desktop-shell and compositor bus names and
  the main list of writable locations, and 60 more to the second list
  (native-messaging manifests, browser profiles, Steam's tree and others).
  This comes on top of the older Flatpak, container-socket and autostart,
  systemd and shell cases. Compositor IPC sockets: 2 apps grant Hyprland's
  (`xdg-run/hypr`, one read-only), none sway's, niri's or i3's. The loss
  matters only on Hyprland. The file-manager and terminal names, added
  later, remove a grant of 3 apps: 2 audio players' `org.xfce.FileManager`
  and a video player's `org.gnome.Nautilus` (they lose "show in folder"
  through Thunar's or Nautilus's own interface; the standard
  `org.freedesktop.FileManager1`, which all three also have, stays, 4.9).
  No Flathub app grants a terminal's name directly; KDE apps'
  `org.kde.*` wildcards covered them already. Terminator, elementary
  Terminal, Dolphin and Kate, added after the #211 and #212 reviews,
  remove no grant: no Flathub app grants one of their names, and the
  wildcards that cover them (`org.kde.*`) were already dropped. Kate
  and Dolphin are Flathub apps and keep their own `<appId>.*`, as
  Nautilus does. The raw-socket filesystems
  remove a grant of 1 app (a D-Bus debugger's `xdg-run/at-spi`); none
  grants `xdg-run/bus` or a Wayland socket.
  The editor, terminal and toolchain locations and the rule for other
  apps' data directories, also added later, drop a grant of about 50 more
  apps, most of them for `~/.var/app` (about 20)
  or Steam's data directory (about 20).
  [architecture.md §5.3](../architecture.md#53-permission-merge-mkprofile)
  has both lists, with examples of affected apps. The report of your
  configuration lists the apps it affects.
- **How to decide.** Re-grant one only for a package you trust. For a
  tool that manages another app's data, prefer the narrowest path it
  needs, for example
  `--filesystem=~/.var/app/com.valvesoftware.Steam/data/Steam/compatibilitytools.d:create`
  rather than Steam's whole data directory, or `~/.var/app:ro` for a
  backup tool that only reads.
- **Recommended.** The default. For a tray icon that the kept names do not
  cover, grant only the tray item's name, for example
  `apps.<name>.permissions = [ "--own-name=org.kde.StatusNotifierItem-2-1" ]`
  ([troubleshooting.md](../troubleshooting.md#an-app-fails-when-it-asks-for-a-bus-name)).
  Re-grant a whole namespace such as `--own-name=org.kde.*` only for a
  package you trust: it covers `org.kde.KWin`.
- **Evidence.** [architecture.md §5.3](../architecture.md#53-permission-merge-mkprofile);
  [What a package can claim](../flatpak-comparison.md#what-a-package-can-claim).
  Unit tests in `lib/tests/test_mkprofile.py` (`test_escape_grants`,
  `test_escape_grants_parent_directories`,
  `test_escape_grants_compositor_ipc`, `test_compositor_ipc_regrant`,
  `test_escape_grants_other_apps_data`,
  `test_escape_grants_code_run_by_unsandboxed_programs`,
  `test_host_exec_locations_table`,
  `test_escape_grants_file_managers_and_terminals`,
  `test_escape_grants_raw_sockets`,
  `test_escape_grants_whole_database`,
  `test_escape_grants_keep_tray_names`,
  `test_flathub_escape_grants_cover_desktop_shells`). Check:
  `proxy-parity` (`tests/proxy_parity.py`: these drops, and the tray names
  kept from a dropped wildcard, are the only bus differences from Flatpak's
  proxy rules across the database, apart from 3.1 and 4.9; a dropped
  wildcard that does not leave its tray names fails the check).

## 4.4 App IDs that only the package chose

- **What.** A package names its own desktop and metainfo IDs. flatnix
  adopts a Flathub entry only when a second signal of the package
  corroborates it (4.11), and never takes a Flathub app's ID as a
  package's own ID. It never
  takes an own ID in the `org.freedesktop`, `org.a11y`, `org.mpris`,
  `org.gtk` or `org.flatnix` namespaces, or one above a Flathub ID. Nor
  does it take one whose subtree covers a desktop shell's or compositor's
  bus name, or that lies below one (`org.gnome.Shell`,
  `org.gnome.Shell.Foo`, `org.gnome.Mutter`, `org.kde.KWin`,
  `org.kde.plasmashell`; the list is `lib/data/escape-bus-names.json`,
  the one 4.3 uses). The package then gets its next own ID, or a
  synthesised `org.flatnix.<pname>` ID. `flatnix-run` refuses an older or
  hand-written profile with such an ID. Unmatched apps get the strict
  profile.
- **Why.** Flatpak ties an app ID to the remote that signed the app. A Nix
  package has no such binding, so its own claims need corroboration.
- **Risk.** The app may own (and so talk to) `<appId>.*` on the session
  bus. At launch, the ID is refused while another program owns a name
  below it, or while the bus would start a host service for one. The
  launcher finds the bus's service files where the bus does: the
  directories of the session bus configuration
  (`/usr/share/dbus-1/session.conf` or `/etc/dbus-1/session.conf` and
  what they include, on NixOS also the `services.dbus.packages`
  directories) and the standard ones, in the bus's order. A name below
  the ID that the bus can start but whose service file the launcher cannot
  find or read is refused too. The standard directories come from the
  launcher's environment (`XDG_DATA_DIRS`, `XDG_DATA_HOME`), not from the
  bus's (the systemd user manager's): if the two differ, the launcher can
  take a file for the one the bus uses when the bus uses another, and the
  bus's built-in data directory is taken to be `/usr/share`. A service that
  starts after the app, and that is not in the escape list, is not
  caught. Two unmatched packages
  with the same `pname` share one synthesised ID, its data and its portal
  permissions. Heuristic matches are never adopted.
- **Default.** As described; no switch. The launch-time checks fail
  closed: a session bus that takes the connection but does not complete it
  (authentication, `Hello`) or does not list its names (`ListNames`,
  `ListActivatableNames`) stops the launch. With no session bus to connect
  to (no address, no socket, nothing listening) the launch goes on without
  a session bus, so a bus that comes up later is out of the app's reach.
- **Who is affected.** Apps without a corroborated Flathub match; the
  report marks them `CHECK`. A package whose own ID lies at or below a
  desktop shell's name gets a synthesised ID, and so a new
  `~/.var/app/<id>`; such packages are desktop components, which 5.1
  normally leaves unsandboxed. A launch can be refused when the session
  bus is unresponsive, or when the host starts a name below the ID from a
  service file the launcher cannot read (or one an unreadable file or
  service directory earlier in the bus's order may shadow). An app
  launched while no session bus runs gets none for that run. The message
  names the bus name or the bus error.
- **How to decide.** Does an unmatched app hold data or portal permissions
  you rely on? Then give it a fixed ID.
- **Recommended.** An explicit `apps.<name>.appId` for unmatched apps you
  rely on. It also skips the launch-time bus checks, since the ID is then
  your choice.
- **Evidence.** [App IDs that only the package chose](../flatpak-comparison.md#app-ids-that-only-the-package-chose);
  [architecture.md §5.2](../architecture.md#52-app-id-resolution-per-group).
  Check: `vm-strict` ("a package-chosen app ID: foreign bus names below it
  are refused", including a name that only a `services.dbus.packages`
  directory provides). Unit tests: `lib/tests/test_mkprofile.py`
  (`test_own_id_not_over_or_under_escape_bus_names`),
  `launcher/src/profile_validate_tests.rs`
  (`own_ids_stay_clear_of_escape_bus_names`), `launcher/src/run/busconf.rs`
  (the configuration reader) and `launcher/src/run/portal_tests.rs` (a
  fake session bus: `launch_checks_fail_closed`,
  `bus_that_never_completes_the_handshake_refuses`,
  `launch_checks_without_a_bus`; the service-file order,
  `service_file_precedence`). `vm-strict` also checks that a launch with
  no session bus to connect to gets no bus.

## 4.5 Sharing `~/.var/app/<id>` with a real Flatpak of the same ID

- **What.** A flatnix app matched to a Flathub entry uses the Flathub app
  ID. It shares `~/.var/app/<appId>`, the per-app runtime directories and
  the portal permission store with an installed Flatpak of that ID. An ID
  that only the package claims (no corroborated match, no `appId` setting)
  is refused at launch while a Flatpak with that ID is installed. The
  `flatpak` shim sends `flatpak run <appId>` of such an ID to the real
  Flatpak.
- **Why.** The two have the same identity, so they share its data.
- **Risk.** Each side can read and change what the other wrote: a
  compromised flatnix build can affect the Flatpak's data, and the other
  way round. Permissions granted through portals to one apply to the
  other. The restrictions of Flatpak's override files for the ID apply to
  both. The document portal answers from the Flatpak's metadata (6.4).
  While the `flatpak` shim is off (3.5), the autostart entries and
  launchers that the portals write for the flatnix app start the Flatpak
  instead, with the Flatpak's permissions and the command and arguments
  the flatnix app chose. Those permissions can include grants that flatnix
  withholds (4.3). The shim binds these lines to the flatnix app; one
  installation per app, or another ID, removes the route, as it removes
  the shared data directory.
- **Default.** Shared for Flathub-matched apps and for an explicit `appId`
  that a Flatpak also uses. Each launch, `flatnix-run --show-permissions`,
  `--file-access` and `flatnix info` (and `flatpak info` through the shim)
  then print one warning on stderr that names the installation and what
  is shared. The output of `--show-permissions` itself is unchanged.
- **Who is affected.** Users who install the same app both through Nix and
  through Flatpak.
- **How to decide.** Install an app one way only. If you need both, give
  the flatnix one another ID with `apps.<name>.appId`. It then starts with
  an empty data directory. With an ID that Flathub does not know it gets
  the strict profile, so grant what it needs with
  `apps.<name>.permissions`.
- **Recommended.** One installation per app.
- **Evidence.** [Same app ID as an installed Flatpak](../flatpak-comparison.md#same-app-id-as-an-installed-flatpak); the
  refusal and the warning are in `launcher/src/run/mod.rs`. Check:
  `vm-strict` ("an app ID of an installed Flatpak is refused"; "a
  Flathub-matched app next to an installed Flatpak of the same ID": it
  starts, uses the shared `~/.var/app/<id>` and warns once).
  `eval-flatpak-shim` checks the build warning that names DynamicLauncher
  apps while the shim is off. Unit tests:
  `launcher/tests/run_refusals_cli.rs`, `run_info_cli.rs` and
  `shim_cli.rs`. Open item in [`TODO.md`](../../TODO.md): an isolation
  switch.

## 4.6 Flatpak override files: restrictions only, fail closed

- **What.** The launcher reads `flatpak override` and Flatseal files for
  the app ID, and the global one, at launch. Their restrictions apply,
  their grants do not. A conditional permission is narrowed by what it can
  evaluate to, not by how it is spelled: the override can drop conditions
  of the profile or make an unconditional grant conditional, but a
  condition the profile does not have is never adopted.
  `devices=!all;if:all:true;` over `if:all:!has-input-device` leaves `all`
  off, where Flatpak would grant it, and removing `fallback-x11` does not
  widen `x11`. The X11 policy (2.1) is applied before the override files
  as well as after them, so the files narrow what the launch would get
  without them: removing `wayland` does not turn the `fallback-x11` the
  policy made of a `runtimeOverrides` `x11` grant (4.7) back into `x11`.
  A broken file stops the launch (exit 125), as in Flatpak. An unreadable
  one also stops it, where Flatpak would ignore it.
- **Why.** An app with home access could write the user's override file
  and grant itself more.
- **Risk.** A launch can be refused because of a file you cannot fix
  without `flatpak override --reset` or root. Grants you made in Flatseal
  have no effect on flatnix apps. A file with grants, such as a global
  Flatseal theme grant (`filesystems=xdg-config/gtk-3.0:ro;`), adds one
  warning line to every launch of the apps it covers.
- **Default.** As described; no switch. Grants are not dropped silently:
  when the files ask for more than the launch gets, the launch prints one
  warning, `Flatpak overrides for <appId> grant <list>; flatnix applies
  only restrictions from these files, which an app that can write them may
  have changed: to grant on purpose, use apps.<name>.permissions`. The list
  names each permission, filesystem, persistent directory, bus name, USB
  query, generic policy value (`[Policy <subsystem>]`), `[X-DConf]` key and
  environment variable the files add, with at most ten entries and the
  number of the others. Environment and `[X-DConf]` values are not shown.
  Control characters, format characters such as bidirectional overrides,
  and other characters that are not graphic are escaped (`\u{202e}`), so
  the list shows what the file says. A filesystem grant that a broader grant
  of the launch already gives is not named: `home` and `~/` paths under
  `host`, `~/` paths under `home`, each at the broader grant's mode. An
  `xdg-*` grant is named even then, because where it points is only known
  at launch. `flatnix info <appId> --show-permissions` lists them all after
  the permissions, as keyfile comments under
  `# Not applied: grants in Flatpak override files`, so that its output
  stays a keyfile.
- **Who is affected.** Users with Flatpak override files. Users with
  Flatseal grants see the warning on each launch until they move the grant
  into Nix or remove it from the file.
- **How to decide.** Keep override files readable, and make grants in Nix.
  A grant that the warning names and that you did not make came from an
  app that can write the file; do not copy it into Nix.
- **Recommended.** Check a restriction with
  `flatnix info <appId> --show-permissions`, and make grants in
  `apps.<name>.permissions`. To silence the warning for a grant you want
  in Flatpak only, make it app-specific in Flatseal rather than global.
  That helps only when the Flatpak app has a different app ID from the
  flatnix app: when the same ID is installed both ways, its app-specific
  file applies to the flatnix app as well, and the warning stays.
- **Evidence.** [architecture.md §6.11](../architecture.md#611-hardening-beyond-flatpak-all-).
  Tests in `launcher/tests/run_info_cli.rs`
  (`malformed_flatpak_override_fails_closed`,
  `flatpak_override_cannot_grant_through_a_conditional`,
  `flatpak_override_restriction_cannot_undo_the_x11_policy`,
  `flatpak_override_grants_are_named_not_applied`: the warning and the
  list for filesystem, bus-name, permission and environment grants, none
  for a file with restrictions only, exit 125 for a broken one;
  `flatpak_override_grants_warning_is_capped`: ten names and the number of
  the others in the warning, all of them in the list) and
  `launcher/src/context/tests.rs` (`ignored_grants_names_what_restrict_to_drops`,
  `ignored_grants_names_usb_a11y_policy_and_dconf`,
  `ignored_grants_escapes_format_characters`,
  `ignored_grants_skips_filesystems_a_broader_grant_gives`;
  `restrict_to_never_grants_*`: no
  permission bit is gained for any profile, override and outcome of the
  host conditions; `restrict_to_cannot_undo_the_x11_policy`: the same with
  runtime overrides and every X11 policy). Check: `vm-strict` ("Flatpak
  override files: restrictions apply, grants do not").

## 4.7 `runtimeOverrides` (experimental)

- **What.** With `runtimeOverrides = true` the launcher reads
  `flatpak override`-style files from `/etc/flatnix/overrides` and
  `~/.local/share/flatnix/overrides` at each launch. These can grant as
  well as restrict. The user directory is below the home directory of the
  user database (passwd), whatever `$HOME` and `$XDG_DATA_HOME` say.
  Every launch masks that one place, so a terminal launch whose shell sets
  another `$XDG_DATA_HOME` cannot leave it writable for an app. Up to
  0.3.1 the directory followed the launch's `$XDG_DATA_HOME`. Files left
  in `$XDG_DATA_HOME/flatnix/overrides` under another value are no longer
  applied, and each launch names them in a warning.
- **Why.** It lets you change an app's permissions without a rebuild, as
  `flatpak override` does. It is off by default because of the risk below.
- **Risk.** The user directory is hidden from every sandbox, also below
  `/run/host/root` and below binds of a parent (`extraBinds`, cli
  `binds`), and the parent directories that a sandbox can write
  are bound over themselves, so the app cannot rename one and plant a
  fresh directory ([roadmap-v2.md §5](../roadmap-v2.md)). The mask does
  not hold if a component of the path is a symbolic link inside a
  directory the app can write: the app can replace the link. And an app
  with read-write `home` or `xdg-data` can still write locations the host
  runs code from (4.2), such as shell start-up files under `home`, or
  `dbus-1/services`, `systemd/user` and `applications` under `xdg-data`.
  From there it can reach the override directory outside any sandbox.
  But grants from these files are made at launch, after the build, so they
  bypass the host-escape filter (4.3), the report and `warnBroadGrants`: a
  file can make grants that flatnix never takes from Flathub, such as
  write access to `xdg-config/autostart`, and nothing at build time shows
  them.
- **Default.** Off. When it is on, the report starts with
  `NOTE: runtimeOverrides is on: ...`: the files can grant at launch,
  including grants flatnix never takes from Flathub, the report shows the
  build-time permissions, and `flatnix info <appId> --show-permissions`
  shows what a launch gets. Below the NOTE, a `CHECK` lists the wrapped
  apps whose read-write grants reach `~/.local/share/flatnix/overrides`
  (`home`, `host`, `host-root`, `~/.local`, `xdg-data`, `~/.local/share`,
  `xdg-data/flatnix` or its `overrides`, the same directories spelled as
  absolute paths in `/home/<user>`, `/var/home/<user>` or `/root`, the
  directories above them (`/home`, `/var/home`, `/var`), or a read-write
  `extraBinds` of one of them), since they can plant a file there.
  `report.json` has `runtimeOverrides` at the top level and
  `overrideDirGrants` per group. An `xdg-data` grant is listed even though
  it reaches the directory only while `$XDG_DATA_HOME` is `~/.local/share`.
  The `CHECK` cannot see a home directory outside these places, or a
  symlink that leads into the directory: these are only known on the
  running system. It covers sandboxed GUI apps. A CLI
  sandbox (`security.flatnix.cli`) with a read-write `binds` entry of one
  of these directories, or started with one of them as its project, can
  plant a file as well: the report's CLI section lists each `bind ... rw`.
- **Who is affected.** Only users who turn it on.
- **How to decide.** Turn it on only if no sandboxed app you distrust has
  read-write `home` or `xdg-data`. With it on, the report's `CHECK` lists
  those apps.
- **Recommended.** Leave it off. If you turn it on, narrow every app the
  `CHECK` lists that you do not trust (`apps.<name>.permissions = [
  "--nofilesystem=host" "--filesystem=home:ro" ]`, plus
  `--nofilesystem=host-root` for an app with `host-root`, or a narrower
  grant), do not give CLI sandboxes read-write binds of these
  directories, and check an app's effective permissions with
  `flatnix info <appId> --show-permissions`.
- **Evidence.** [roadmap-v2.md §5](../roadmap-v2.md) ("Limit of the mask").
  Check: `vm-strict` ("runtime overrides: user files apply, bad ones abort",
  "runtime overrides: a home app cannot see or write the directory", which
  also tries to rename each parent and to write through a writable
  `/run/host/root`);
  `report-runtime-overrides` (the NOTE and the `CHECK` with it on, neither
  with it off). Unit tests in `lib/tests/test_mkprofile.py`
  (`RuntimeOverridePlanters`), `launcher/src/run/exports.rs`
  (`hidden_dirs_pin_their_writable_parents`,
  `hidden_dirs_stay_hidden_below_host_root`),
  `launcher/src/run/refusal_tests.rs`
  (`override_dir_parents_pinned_below_parent_binds`,
  `missing_hidden_dirs_are_created_when_the_sandbox_could_create_them`,
  `override_and_flatpak_dirs_hidden_whatever_xdg_data_home`,
  `runtime_overrides_read_below_the_passwd_home_only`,
  `var_dirs_below_the_passwd_home_hidden_whatever_home`),
  `launcher/tests/run_info_cli.rs`
  (`runtime_overrides_below_xdg_data_home_are_not_applied`),
  `launcher/tests/run_refusals_cli.rs`
  (`extra_bind_of_a_parent_masks_the_override_dir`,
  `cli_bind_of_a_parent_masks_the_override_dir`,
  `cli_project_root_never_shows_a_hidden_dir`), `launcher/src/run/cli.rs`
  (`c1_refusals`) and
  `launcher/src/overrides.rs` (`refuses_a_directory_others_can_write`).

## 4.8 Permission changes on update: shown, not prompted

- **What.** An app's permissions follow the vendored database and
  nixpkgs, so updating flatnix (a flake bump) can change them. flatnix
  shows the change instead of asking:
  - each generation records its sandboxes in a manifest, and activation
    prints the apps whose sandbox the new generation widens or narrows;
  - `flatnix-permissions-diff` compares any two generations;
  - an optional baseline (`permissionChanges.baseline`) warns, or fails
    the evaluation, when an app's Flathub permissions changed;
  - the optional `broadGrantsCheck = "error"` (4.2) fails the build of
    any app that gains a broad filesystem grant you have not
    acknowledged, however the builder found its app ID;
  - the report shows the database's generation date, and evaluation warns
    when it is more than `databaseMaxAgeDays` older than nixpkgs;
  - when Flathub renames an app (end-of-life rebase), `~/.var/app/<old>`
    moves to the new ID at the first launch, with a symlink left behind,
    unless a real Flatpak of the old ID is installed.
- **Why.** A declarative switch has no point at which to ask "Proceed?"
  as Flatpak does.
- **Risk.** The activation notice never stops a switch: an app can gain
  permissions if nobody reads it. The baseline covers only the Flathub
  layer of the apps it lists, not your own `apps.*` settings, new apps or
  flatnix's policy layers. `broadGrantsCheck` covers new apps too, but
  only broad filesystem grants: a new bus name, device or socket passes
  it. The manifest in `/etc` is world-readable, as
  are the profiles and the store. The age check needs a reference date: a
  non-flake nixpkgs evaluated purely gives none, and then nothing is
  checked. Two packages of one renamed app with different pinned IDs can
  end up sharing one data directory. An app that an update leaves
  unsandboxed (5.1, 5.6) drops out of the manifest: the notice and
  `flatnix-permissions-diff` show it as `removed`, and `--exit-code` does
  not count it. The report lists it. For 5.6 the report marks it `CHECK`,
  and evaluation warns when a package attribute is the cause.
- **Default.** `permissionChanges.onActivation = true` (a notice on every
  switch), no baseline, `broadGrantsCheck = "off"`,
  `databaseMaxAgeDays = 90`, migration on.
- **Who is affected.** Everybody who updates, and most of all
  configurations that update unattended (CI, auto-upgrade).
- **How to decide.** Do you read the activation output? If updates run
  unattended, set a baseline with `baselineCheck = "error"`, so that a
  Flathub permission change stops the update until someone reviews it.
  `broadGrantsCheck = "error"` stops it only for the most dangerous kind
  of change, a new broad filesystem grant, but for every app, also those
  you install later. If you pin flatnix on purpose,
  `databaseMaxAgeDays = null` turns off the age warning.
- **Recommended.** Keep the defaults and update the flatnix input together
  with nixpkgs. Before switching, compare with
  `nixos-rebuild build && flatnix-permissions-diff /run/current-system ./result`.
  For unattended updates, set `permissionChanges.baseline` with
  `baselineCheck = "error"`. If you review updates, also set
  `broadGrantsCheck = "error"` (4.2). To keep a renamed app's old ID and
  data, pin `apps.<name>.appId` to the old ID on every package that
  provides it.
- **Evidence.** [updates.md](../updates.md) (§1 age, §2 permission changes,
  §3 end-of-life and data migration);
  [Distribution and lifecycle](../flatpak-comparison.md#4-distribution-and-lifecycle)
  in the Flatpak comparison. Checks `eval-updates` and
  `permission-changes`; `launcher/src/permdiff.rs`,
  `launcher/tests/permissions_diff_cli.rs`, `launcher/src/run/appdata.rs`;
  `lib/tests/test_mkprofile.py` `UpdateTrust`. For `broadGrantsCheck`, the
  evidence listed under 4.2.

## 4.9 Grants of names that share a desktop shell's connection are narrowed

- **What.** Some desktop shells and compositors serve several well-known
  names on one D-Bus connection, including names that 4.3 never takes
  from Flathub. A session-bus `talk` or `own` grant of one of their other
  names is lowered to `see` plus call and signal rules for that service's
  own object paths. This covers gnome-shell with
  mutter, kwin_wayland, plasmashell and cinnamon with muffin, for example
  `org.gnome.Mutter.IdleMonitor`, `org.freedesktop.ScreenSaver` and
  `com.canonical.Unity` on Plasma, `org.freedesktop.Notifications` on
  Plasma and Cinnamon, `org.cinnamon.ScreenSaver` and
  `org.kde.kglobalaccel`. It also covers the file managers Nautilus,
  Nemo, Thunar and Dolphin, which serve `org.freedesktop.FileManager1` on
  the connection of their own name (4.3): a grant of `FileManager1` reaches
  only `/org/freedesktop/FileManager1` (`ShowItems`, `ShowFolders`,
  `ShowItemProperties` and the standard interfaces), whichever program
  owns it. It applies whoever wrote the grant. The app's
  implicit `--own=<appId>.*` cannot be narrowed, so an app ID that covers
  one of these names, or lies below one of the shells' own names, is
  refused at launch. This is stricter than Flatpak, which passes the
  grant to the whole connection.
- **Why.** xdg-dbus-proxy applies talk rights per connection, not per
  name, so a grant of one name would cover the rest of the shell's
  connection. 4.3's filter only removes grants of the shell's own names,
  and only from Flathub.
- **Risk.** Security: the table lists known processes (versions read in
  architecture.md §6.7) and cannot be complete. Another shell, or a
  plugin that registers a name inside one of these processes, is not
  covered. Functionality: an app reaches only the service's objects, not
  other objects of the process. A grant of a wildcard above one of these
  names (`org.freedesktop.*`, `org.gtk.*`) is lowered as a whole and
  loses `talk` to every other name it covers, with a warning at launch.
  `own` of one of these names becomes `see`. An app whose ID covers one
  of these names (for example `org.kde.klipper`) does not start (exit
  status 126) until it gets another `apps.<name>.appId`.

  Security, `FileManager1` on Nautilus: what stays reachable still makes
  the host file manager parse files the app names. Nautilus opens a
  regular file passed to `ShowFolders`, or the parent of a URI passed to
  `ShowItems` when that parent is a regular file (`file:///…/a.zip/x`),
  by showing its folder and, in browse mode, activating it
  (`src/nautilus-freedesktop-dbus.c`; `nautilus-window-slot.c`,
  `handle_regular_file_if_needed`). When the file is an archive whose
  default handler is Nautilus itself (`nautilus_mime_file_extracts`, the
  case on GNOME without an archive manager), activating it extracts it
  into its folder. So an app that can write an archive somewhere on the
  host gets it parsed by the host's archive libraries (gnome-autoar,
  libarchive) outside any sandbox, with the extracted files written next
  to it. An app can also name an archive that is already on the host,
  outside its grants, and have it extracted into a directory the app
  itself cannot write. Flatpak passes the same calls (it gives
  `FileManager1` talk to the whole connection). flatnix does not narrow
  further: xdg-dbus-proxy filters by method and object path, not by
  argument, and both `ShowFolders` and `ShowItems` reach this path, so
  the only narrower rule is no `FileManager1` at all, which would break
  "show in folder" in about 95 apps (Who is affected). To avoid it,
  remove the grant for an app
  (`apps.<name>.permissions = [ "--no-talk-name=org.freedesktop.FileManager1" ]`),
  The archive is then still read on the host by whichever app is the
  archives' default handler: an archive manager such as File Roller,
  once installed, opens it instead of Nautilus extracting it.
- **Default.** On, for every app and whoever wrote the grant (Flathub,
  `apps.<name>.permissions`, override files), whichever process owns the
  name at run time.
- **Who is affected.** In the vendored database 494 apps have a grant
  that is narrowed, mostly `org.freedesktop.Notifications` (392) and
  `org.freedesktop.ScreenSaver` (115), then
  `org.gnome.Mutter.IdleMonitor` (30), `com.canonical.Unity` (17) and
  `org.cinnamon.ScreenSaver` (8). Since `org.freedesktop.FileManager1`
  joined the table, about 95 apps have a narrowed grant of it (about 60
  of them had no narrowed grant before), most of them browsers and chat
  clients with "show in folder"; one file manager
  that owns `FileManager1` keeps only `see` of it and can no longer serve
  it to other programs. None has a wildcard above one of these
  names, and no Flathub app ID is refused. One app's `org.Cinnamon` grant
  is removed by 4.3. Notifications, idle inhibition, idle time, global
  shortcuts and the other services keep working, because their clients
  call the service's own objects. An app that used another interface of
  the shell through such a name stops working there (`AccessDenied`).
- **How to decide.** Keep the default. Grant the whole connection only
  to an app you trust as much as the shell itself, by granting the
  shell's own name, for example `apps.<name>.permissions = [
  "--talk-name=org.kde.plasmashell" ]`; this is a 4.3 host-escape grant.
  Replace a wildcard such as `org.freedesktop.*` with the names the app
  needs.
- **Recommended.** The default; no configuration.
- **Evidence.** [architecture.md §6.7](../architecture.md#67-d-bus-proxy)
  (the table, with object paths and sources);
  `launcher/src/run/proxy.rs` `SHARED_CONNECTIONS` and its unit tests
  (`shared_connection_grants_reach_only_their_service`,
  `shared_connection_grants_keep_their_signals`,
  `shared_connection_explicit_and_unrelated_grants_unchanged`,
  `shared_connection_wildcards_lowered`, `shared_connection_table`,
  `app_id_covering_a_shared_connection_is_refused`); `vm-sockets`
  ("session bus: names on a desktop shell's connection reach only their
  objects": the launcher's proxy against a host process that owns such
  names on one connection, by the granted and by the unique name);
  `proxy-parity` accepts these narrowed grants, and no other change, as a
  difference from Flatpak's proxy rules. Runs
  of xdg-dbus-proxy 0.1.9 against the same kind of service also showed
  that the services' own signals still arrive and those of other objects
  do not.

## 4.10 Apps that Flathub rebased: the package's ID wins

- **What.** Flathub's `eolRebase` points an end-of-life app ID to another
  ID, both for renames and for apps that another program supersedes. A
  package that matches the old ID keeps it, with the old entry's
  permissions and `~/.var/app/<old>`; the report notes where Flathub
  points. A package that matches the new ID and itself declares the old
  one (metainfo `<replaces>` or `<provides>`, a launchable or a desktop
  file under the old name) is a rename: it gets the new ID, and its data
  in `~/.var/app/<old>` moves at its first launch. Pin either ID with
  `apps.<name>.appId`.
- **Why.** The database does not say whether a rebase is a rename. Taking
  the target would run a superseded program under its successor's ID,
  with the successor's permissions and data directory. A renamed app
  whose package still uses the old ID in its own code would lose its
  GApplication and MPRIS bus names, which the session-bus proxy allows
  only below the app ID.
- **Risk.** The old entry's permissions are frozen at end-of-life. When
  the program needs a grant that only the new entry has, the app misses
  it until it is added with `apps.<name>.permissions`; when the new entry
  dropped a grant, the app keeps it. A rename to a package version that
  does not declare its old ID moves no data: the app starts with an empty
  `~/.var/app/<new>`, and the old directory stays where it was.
- **Default.** As described; no switch.
- **Who is affected.** Packages whose Flathub match has an `eolRebase`;
  the report marks them `NOTE: Flathub moved <old> to <new>`. When a
  package update changes the ID, the permission-changes summary
  (4.8) lists it.
- **How to decide.** Is the new ID the same program, and does the package
  version you run use it? Then pin the new ID. A pinned ID does not move
  data, so move `~/.var/app/<old>` yourself if you want to keep it.
- **Recommended.** The default. Review the app's permissions when the
  report shows the note.
- **Evidence.** [updates.md §3](../updates.md#3-end-of-life-apps-and-renamed-apps);
  `lib/mkprofile/flatnix_mkprofile/appid.py` `Database.eol_identity`;
  `lib/tests/test_mkprofile.py` `EolRebaseIdentity` (real database
  entries: superseded apps, renamed apps whose package still ships the old
  ID, a declared rename, and a successor that declares nothing).
  `launcher/src/run/appdata.rs` holds the migration tests. No VM test
  launches a rebased app.

## 4.11 A Flathub ID the package ships: what corroborates it

- **What.** A package gets a Flathub app's identity and permissions from
  strings it controls, so flatnix counts the signals that name the app
  (architecture.md §5.2, *Corroboration* and *Confirmed IDs*), each once:
  - `id`: one of its metainfo, launchable, provides or desktop IDs is the
    app's, directly or through a curated `byDesktopId` alias;
  - `program`: one of its program names (desktop `Exec` programs, `bin/*`,
    `meta.mainProgram`) is the app's command, a binary the desktop-ID
    index lists for it or the last component of its ID, or a curated
    `byBinary` alias;
  - `pname`: its Nix package name is a curated `byPname` alias of the app,
    or one of those names;
  - `homepage`: its `meta.homepage` is the homepage Flathub lists.

  Names are compared without case, a leading `.`, wrapper and launcher
  suffixes, and word separators: `orca-slicer` is `OrcaSlicer`. Two signals
  adopt the match: the one that found it and one more. A desktop ID alone,
  a curated alias alone, or a homepage alone adopts nothing; it stays a
  candidate in the report. Three signals *confirm* it, as does an
  `apps.<name>.appId` you set. An adopted but unconfirmed match keeps its
  Flathub permissions except the broad ones: `home`, `host`, `host-os`,
  `host-root`, `host-etc`, `xdg-config`, `xdg-data`, `~/.config`,
  `~/.local` and `~/.local/share` in any mode, and `--device=all`, which
  becomes `--device=dri`.
- **Why.** The ID, the program names and the package name are the
  package's own claim. Without a second signal, any package that ships
  `com.visualstudio.code.desktop`, or that is named like a curated alias,
  would get that app's identity. Without the third, a package that ships
  a Flathub app's desktop file and names its program after the app's
  command gets that app's write access to your home directory, and can
  plant code in `~/.config/nvim`, `~/.bashrc` or an autostart entry.
  In the database snapshot about 1000 Flathub apps grant `home` or `host`
  writable, about 800 `--device=all`, and about 1700 (two in five) at
  least one of the withheld grants. A program name
  that differs only in spelling, a package name or a homepage that is the
  app's, shows that the package probably is that app: without them, apps
  such as ProtonUp-Qt and OrcaSlicer got a synthesised ID and the strict
  profile.
- **Which signals count as independent.** Each signal is a separate field
  that someone sets on its own: the IDs and program names come with the
  upstream sources, the package name and homepage are written in the Nix
  expression. Any three of the four include one of the Nix expression's,
  so a desktop file and a binary name in a tarball are not enough for the
  broad grants. A `pname` alias and a program of the same name count
  twice, because the packager chose one and upstream the other.
- **Risk.** All four signals come from the package. A package written to
  pose as an app sets all four: a matching desktop file, binary, `pname`
  and `homepage` cost nothing to write, and it then gets the app's
  identity and broad grants, as before. What changes is that the claim
  has to be in the Nix expression, where a reviewer reads it, and that a
  fork, plugin or launcher that ships another app's desktop file and
  program name under its own package name and homepage no longer gets
  that app's home or host access by accident. The curated alias table
  says which package names belong to which app; it does not check that a
  package with that name is that program. The grants that let an app run
  code on the host are never taken from Flathub (4.3), whatever the match.
  The other way round, a real app whose package differs from Flathub's in
  two of the four fields (its programs and package name are named after
  the project, its homepage another URL) loses its broad grants until you
  confirm it, and may not open files outside the directories it keeps.
- **What an unconfirmed match still keeps.** Only the grants listed
  under What are withheld. A package that two signals tie to a Flathub
  app still gets that app's other grants, sensitive ones included. In the
  database snapshot (about 4200 entries), about 400 entries ask for at
  least one of these:
  - `--device=input`, raw keyboard, mouse and controller input (about 50);
    with `--device=all` it is the device most likely to be missed
  - the `ssh-auth` socket, which lets the app use your SSH keys through
    the agent (about 90), and the `gpg-agent` socket (about 30)
  - credential paths: `~/.ssh` (about 10, read-only: a writable grant is
    dropped as a host escape, 4.3), `~/.gnupg` (likewise, about 15),
    `~/.kube` and `~/.aws` (fewer than 5 each), and `xdg-run/keyring`
    (about 30)
  - `~/.var/app` or a directory in it: other apps' data (about 90; the
    parts that are host escapes aside, 4.3)
  - `/media`, `/run/media` (about 150 each) and `/mnt` (about 70):
    removable and mounted drives
  - `--device=kvm` and `--device=usb` (one or two apps each).
  These are not gated by the app ID today; whether they should be is an
  open decision. If an app you do not trust asks for one, revoke it in
  `apps.<name>.permissions` (for example `"--nosocket=ssh-auth"`) or pin
  the strict profile's ID with `apps.<name>.appId`.
- **An entry keyed by app ID applies to the ID, not to a package.** An
  `apps."<appId>"` entry (architecture.md 5.9) applies to every package
  whose resolved ID is `<appId>`: one that two signals tie to that
  Flathub app, confirmed or not, and one whose own, non-Flathub ID it is
  (4.4). A package that poses as the app therefore also gets the
  permissions and every other setting you gave the real app there, and its `permissions` merge after the
  `nix-unconfirmed-id` layer, so a grant you gave there is not withheld.
  Key per-app settings that add access by package name
  (`apps.<pname>`), which only that package matches.
- **Default.** Two signals adopt, three confirm; no global switch. The
  report marks each unconfirmed app that lost a grant with
  `CHECK: app ID <id> not confirmed (<method> match; signals: <list>; 3
  needed): broad grants withheld: <grants>; if this package is <id>,
  confirm it with apps.<name>.appId = "<id>";`. When `--device=all` was
  withheld it adds `--device=all became --device=dri (the GPU only): game
  controllers and other input devices may stop working until the app ID
  is confirmed;`. For a `flatnix.lib` call it names the function's
  argument, for example `the flatnix.lib.wrapPackage argument appId =
  "<id>";`. The manifest has
  `identitySignals`, `identityConfirmed` and `identityWithheld`.
- **Who is affected.** Earlier releases adopted an alias hit without a
  second signal and kept the broad grants of every match. An app that
  only an alias names now gets the strict profile; one that two signals
  name loses its broad grants. Of the 80 measured apps of the app
  matrix (Flathub's 100 most installed), 4 lose a grant: 3 their `host`
  grant (one read-only), 3 `--device=all`; none lost its match
  ([confinement.md](../confinement.md)). Apps that need every device
  node, such as emulators that read game controllers, need their ID
  confirmed for that.
- **How to decide.** Is the matched ID the app you installed? The report
  shows the ID, `method` and the signals for every group. If it is, and
  you want it to have Flathub's broad grants, set the line its `CHECK`
  gives, for example `apps.example-editor.appId = "org.example.Editor";`. If it is
  not, pin another ID or the strict profile's synthesised one with
  `apps.<name>.appId`. An `acknowledgedBroadGrants` entry does not
  confirm an ID: it accepts a grant, not the package's claim to be the
  app. You can also grant only what the app needs, for example
  `apps.<name>.permissions = [ "--filesystem=xdg-documents" ];`, and leave
  the ID unconfirmed.
- **Recommended.** The default. Confirm the IDs of the apps you know need
  their broad grants, after checking that the package is the app.
- **Evidence.** `lib/mkprofile/flatnix_mkprofile/appid.py` (`SIGNALS`,
  `CONFIRMING_SIGNALS`, `_resolve`), `wrap.py` `unconfirmed_id_layer`;
  `lib/tests/test_mkprofile.py`: `IdentitySignals` (each step, alias hits
  by package name, desktop ID and binary, overrides),
  `UnconfirmedIdGrants` (every gated grant in any mode, conditional
  devices, a grant the user gives again, the report line),
  `PosingAsAFlathubApp` (a package that ships `dev.zed.Zed.desktop` and a
  `zed` program gets the ID but not `home`; with `appId` or three signals
  it keeps it), `test_corroboration_homepage_and_spelling` and
  `RealPackageIdentity` (ProtonUp-Qt, OrcaSlicer and others with the real
  database). The app matrix (docs/app-matrix.md) checks the app IDs of the
  100 most installed Flathub apps.

## 4.12 Ephemeral runs keep portal documents and grants

- **What.** `flatnix-run --ephemeral <appId>` and
  `apps.<name>.ephemeral = true` give an instance a fresh, empty
  `~/.var/app/<appId>`, kept in memory in the instance's private
  directory under `$XDG_RUNTIME_DIR` and deleted when the instance exits.
  Only that directory is replaced. Documents the app opens through the
  document portal or the file chooser, the paths of its filesystem grants,
  portal permissions stored for its app ID, secrets in a keyring and
  anything sent over the network are real and stay.
- **Why.** The data directory is where an app keeps its history, caches,
  sessions and configuration, so replacing it gives a clean,
  leave-nothing-behind run without changing the app's permissions. The
  document portal and filesystem grants are how the user hands the app
  real files; replacing them as well would make the app useless for
  editing anything.
- **Risk.** A user may take an ephemeral run for a throw-away sandbox. It
  is not one: the app has the same permissions as in a normal run, can
  change the same files outside its data directory, and can leave
  traces in shared places (`$XDG_RUNTIME_DIR/app/<appId>` until logout,
  the portal permission store, the keyring). The data lives in memory:
  an app that writes a lot can fill the runtime directory, whose size is
  limited (by default about a tenth of the RAM), and other programs of
  the session then fail to create files there. A launch while an instance
  of the same app runs in the other mode is refused, because the two
  would share D-Bus names and runtime files and a launch could open in
  the other instance; two launches at the same moment are not serialised.
  The check covers launches through `flatnix-run` only: a D-Bus
  activation or `Activate`/`Open` call on a name that a running
  ephemeral instance owns opens in that instance, and nothing it writes
  is kept.
- **Default.** Off. `--ephemeral` affects one launch;
  `apps.<name>.ephemeral` every launch of that app.
- **Who is affected.** Only users who turn it on.
- **How to decide.** Use it to try an app, to open something once
  without history or caches, or to start an app with its default
  configuration. Do not rely on it to contain an app you do not trust
  with your files: narrow its permissions instead
  ([Narrowing broad grants](../configuration.md#narrowing-broad-grants)).
  Set `limits.memoryMax` for an app that caches much, which also bounds
  the memory its ephemeral data uses.
- **Recommended.** Off; `--ephemeral` for single runs.
- **Evidence.** [Ephemeral runs](../configuration.md#ephemeral-runs);
  `launcher/src/run/ephemeral.rs`, the mode check in
  `launcher/src/run/instance.rs` (`mode_conflict`, unit test
  `running_instances_and_mode_conflicts`), the dry-run test
  `ephemeral_data_directory` in `launcher/tests/run_refusals_cli.rs`, and
  `vm-process` ("an ephemeral run leaves nothing behind": nothing under
  `~/.var/app/<appId>` or in the instance directory after exit, the mode
  refusals). The document portal is not exercised in an ephemeral run.

## 4.13 Source provenance is the package maintainers' claim

- **What.** The report shows, for every app, `provenance=source`,
  `binary` or `unknown`, taken from the package's `meta.sourceProvenance`
  (the `lib.sourceTypes` `fromSource`, `binaryNativeCode`,
  `binaryBytecode` and `binaryFirmware`). An app whose package lists a
  binary type and that keeps a broad Flathub grant or a `host` or
  `host-root` grant gets
  `NOTE: binary app (<types>) with broad grants: <grants>`. `report.json`
  has the same as `provenance` and `sourceProvenance` per group; the
  profile (`match.sourceProvenance`) and the permissions manifest record
  the package's values when it sets them.
- **Why.** An app built from a binary that nixpkgs downloads (a vendor's
  release, a `.deb`, an AppImage, a JAR) runs code that no one built from
  source in nixpkgs. With a broad grant that code reaches your files.
  Seeing which apps are in that position helps decide which grants to
  narrow first.
- **Risk.** `meta.sourceProvenance` is metadata that package maintainers
  set by hand. flatnix does not verify it. `source` is a claim, not a
  proof: a package can be marked `fromSource` and still fetch binaries
  during its build or bundle prebuilt libraries. Most packages do not set
  the attribute at all; they show `unknown`, which does not mean "from
  source" and does not mean "binary". A package that lists several types,
  one of them binary, shows `binary`. A value that is not a source type
  makes the result `unknown`. The package controls the attribute, and
  nixpkgs only checks its type when `config.checkMeta` is set, so the
  builder keeps only the four `lib.sourceTypes` names and records any
  other value as an empty string: the package's own text never reaches
  the report, the profile or `flatnix-permissions-diff`, where it could
  pose as a report line or a `CHECK`. Only the wrapped package's own `meta` is
  read: an app of another package inside an aggregate (a `buildEnv`, a
  `symlinkJoin`) shows `unknown`, because the builder does not see that
  package's `meta`. The attribute changes nothing in the sandbox; it is
  report information only.
- **Default.** On as report information, since it only adds a column and
  a `NOTE`. There is no build check for binary apps. `unknown` is shown as
  it is, not hidden. `flatnix-permissions-diff` never counts a change of
  the field as a widening, and it compares a baseline without the field
  (written by an older flatnix) as before, so the first update after this
  does not flag every app; a package that drops the attribute shows as
  `-> (unset)`.
- **Who is affected.** Everyone who reads the report: one more column on
  each app line, and a `NOTE` for binary apps with broad grants.
- **How to decide.** For an app with the `NOTE`, ask whether it needs the
  grant. Narrow it with `apps.<name>.permissions`
  ([Narrowing broad grants](../configuration.md#narrowing-broad-grants));
  `broadGrantsCheck = "error"` (4.2) makes every unacknowledged broad
  Flathub grant fail the build, binary or not. Do not read `source` or
  `unknown` as a reason to trust an app with a broad grant.
- **Recommended.** Read the `NOTE`s; narrow the grants of binary apps that
  do not need them.
- **Evidence.** `lib/mkprofile/flatnix_mkprofile/wrap.py`
  `source_provenance` and `Plan.group_source_provenance`,
  `lib/mkprofile/flatnix_mkprofile/cli.py` `binary_broad_note`;
  `lib/tests/test_mkprofile.py` `SourceProvenance` (the mapping, the
  column, the `NOTE` and when it is absent); the `lib-tests` check
  `source-provenance` (a package marked `binaryNativeCode` with Flathub's
  `host` grant gets the `NOTE`, the profile and the manifest record the
  values, a `fromSource` package and one without the attribute do not get
  it); `launcher/src/permdiff.rs`
  `source_provenance_is_never_a_widening` (an old manifest without the
  field compares cleanly) and `source_provenance_never_shows_package_text`;
  the `lib-tests` check `source-provenance` and `SourceProvenance` in
  `test_mkprofile.py` also feed in values with a newline, an escape
  character and a bogus `shortName`.

## 4.14 Narrowed broad grants (`strictness = "narrowed"`)

- **What.** `security.flatnix.strictness = "narrowed"`, or
  `apps.<name>.strictness = "narrowed"` for one app, replaces broad
  filesystem grants of an app's Flathub entry (4.2) by narrow ones. The
  rules are a curated table, `lib/data/narrowing.json`, keyed by grant and
  never by app. `home`, `host` and `host-root` become `xdg-documents` and
  `xdg-download` in the grant's own mode, and the app opens every other
  file through the FileChooser portal, which hands it the file through the
  document portal. `host-os` and the whole `xdg-config`, `xdg-data`,
  `~/.config`, `~/.local` and `~/.local/share` have no rule and are kept:
  apps read programs, settings and shared data there that the FileChooser
  portal does not replace. A rule applies only when one of the app's
  programs, or a library or plugin it loads, carries the client code of
  `org.freedesktop.portal.FileChooser` (GTK 3 and 4, Qt's
  `xdgdesktopportal` platform theme, Chromium, Electron), found by the same
  search the X11 policy uses for Wayland support. For this signal the
  search also reads the GObject introspection typelibs (`*.typelib`) in
  every store directory under `lib/` that an app's wrapper names, such as
  the entries of `GI_TYPELIB_PATH`, except directories of the wrapper's
  own package, and follows the library each typelib loads. A Python or
  JavaScript GTK app, which loads GTK only through its typelib, shows the
  signal too. It follows only absolute store paths, the form nixpkgs
  writes into typelibs. Typelibs are read under bounds of their own (128
  per directory, 16 MiB each, 8 libraries each), apart from the byte
  budget of the rest of the search; real typelibs are far smaller. The
  X11 policy's search does not read typelibs. A grant that an
  `apps.<name>.permissions` adds, or that an
  `apps.<name>.acknowledgedBroadGrants` lists, is never narrowed. A grant
  whose key an `apps.<name>.permissions` sets itself, whether it grants
  the key again (`--filesystem=home:ro`) or revokes it
  (`--nofilesystem=home`), is left to that setting: the rule adds no
  replacement directories on top of it. The table has no per-app
  exceptions.
- **Why.** About a quarter of Flathub's apps have one of these grants, and
  many use it mainly to open and save files the user picks, which the
  FileChooser portal covers without the grant. The signal shows that the
  app's toolkit can call the portal, not that the app does: every GTK 3
  app carries the client code, but only GTK 3's native file chooser uses
  the portal, and GTK 3 apps are the most likely to break. Narrowing each app by hand
  (4.2) takes a decision per app; the rules make one decision for all of
  them, which the user can undo per app. In the app matrix the rules
  leave no measured app with `home` or the whole host once the typelibs are
  followed ([confinement.md](../confinement.md)). The kept grants are
  rare: of the roughly 4,200 apps in the Flathub database, about 20 have
  `host-os` and about 10 the whole `xdg-config`, `xdg-data`,
  `~/.config` or `~/.local/share`, and no measured app of the matrix has
  any of them. `host-os` holds the host's programs and libraries, which no user
  directory replaces; the others hold settings and data of other
  programs, which the FileChooser portal does not hand over. A rule for
  them would need apps to test it with, so they stay kept.
- **Risk.** Narrowing only removes access: the narrowed profile reaches no
  path that the same configuration reaches without the option, a
  read-only grant stays read-only, a replacement that the entry already
  grants more widely is left as it is, and a broad key that
  `apps.<name>.permissions` grants or revokes itself gets no replacements. Nothing the app controls can widen its sandbox through it. The
  signal is the app's own code, so an app can avoid narrowing by not
  carrying the portal's client code; it then keeps the grant it has
  without the option. A typelib in a directory the app's wrapper
  names, outside the wrapper's own package, can likewise point the search
  at any library in the store; it
  can only make the app look as if it could use the portal, which
  narrows it, and never widens anything. A GObject introspection app
  calls the portal only through dialogs that use it: GTK 4's
  `GtkFileDialog` and `GtkFileChooserNative` and GTK 3's
  `GtkFileChooserNative` do, a plain `GtkFileChooserDialog` does not. The cost is breakage. Apps that find files on their
  own lose the files they could reach before: photo and music libraries
  that scan folders, editors and IDEs that open a folder by path,
  recent-file lists and command-line arguments that name host paths, and
  apps that manage files in a fixed folder of the home directory (an
  AppImage manager that moves AppImages into its own folder and writes
  launchers to `~/.local/share/applications` loses both). The
  signal shows that the app can call the portal, not that every dialog of
  it does: a GTK 3 app that uses its own file dialog instead of the
  portal's shows only the files of its sandbox. The document portal can
  hand over folders too, but only when the app asks for one through it.
  `xdg-documents` and `xdg-download` are the directories your
  `user-dirs.dirs` names, as under Flatpak. An app that keeps a writable
  `xdg-config` or `~/.config` (kept, no rule) can rewrite that file and
  point either directory at any other path; from its next start, the
  replacement reaches that path. Narrowing then protects little, as under
  Flatpak, though the app gains nothing the original grant did not give.
  A writable Flathub grant of `xdg-config/user-dirs.dirs` itself is
  dropped as a host-escape grant
  ([4.3](#43-host-escape-grants-are-not-taken-from-flathub)).
  The report still marks such a grant as narrowed; check the
  `not narrowed` lines for a writable `xdg-config` or `~/.config`. With
  `documentPortal = false` the files the user picks do not reach the app.
- **Default.** `"flathub"`: the grants are applied as Flatpak applies
  them, and the profiles, wrappers and report are as without the option.
  Turning it on changes only the apps with a broad grant that a rule
  covers and that show the signal.
- **Who is affected.** Only users who turn it on, and of their apps those
  with a narrowed grant. `broadGrantsCheck = "error"` treats a narrowed
  grant as resolved, so an app the rules narrow no longer stops the build.
- **How to decide.** Turn it on if you want broad grants gone by default
  and prefer fixing an app that breaks over reviewing every app. Read the
  report: each narrowed grant is marked
  `NOTE: narrowed: <grant> -> <replacement>, FileChooser portal`, with the
  program and library that carry the signal, and each broad grant the
  option keeps is marked `NOTE: not narrowed: <grant> (<reason>)`. For an
  app that needs more, add the folders it needs with
  `apps.<name>.permissions`, or set `apps.<name>.strictness = "flathub"`,
  or list the grant in `apps.<name>.acknowledgedBroadGrants`.
- **Recommended.** Off for a system you do not watch, on for one where you
  read the report after updates. The app matrix can run with the rules
  (`scripts/app-matrix --strictness narrowed`,
  [app-matrix.md 9](../app-matrix.md#9-local-use)); compare its result
  with a run without them to see which apps they break.
- **Evidence.** [Narrowing by rule](../configuration.md#narrowing-by-rule-strictness--narrowed);
  `lib/mkprofile/flatnix_mkprofile/narrowing.py` (the table's validation:
  every broad grant named, only user directories as replacements, only
  grants that cover them replaced), `Plan.apply_narrowing` in `wrap.py`,
  `ExecScanner.file_chooser_portal` in `component.py`. Unit tests in
  `lib/tests/test_mkprofile.py`: `Narrowing` (each rule in each mode, the
  rules' signal, kept grants and their reasons, user and acknowledged
  grants untouched, no replacement on top of a key the user grants or
  revokes, a replacement never lowering a grant, only removal compared
  with the default mode under the same `apps.<name>.permissions`,
  global and per-app values, `broadGrantsCheck`, the report's lines) and
  `FileChooserPortalDetection` (also the typelib path: a wrapper that sets
  `GI_TYPELIB_PATH`, a typelib that names GTK by its store path, invalid
  typelibs and names ignored, the bounds, and the X11 policy's search
  unchanged). Checks: `lib-tests` `narrowing` (a real
  build of GNOME Text Editor, whose Flathub `host` grant becomes
  `xdg-documents` and `xdg-download` with GTK 4 as the evidence; a grant
  the configuration adds stays; the default profile keeps `host`) and
  `eval-narrowing` (the default leaves every wrapper's spec unchanged; the
  options reach it). The app matrix's narrowed mode, run locally in its
  VM for the two Python GTK apps of the matrix (PDF Arranger and Gear
  Lever): both start and show the same window as without the option
  (which shows that they start, not that every feature works),
  and the matrix's check of the home directory finds none of its canary
  files in their sandbox (without the option it finds three, through
  `host`); the generated figures are in
  [confinement.md](../confinement.md). CI does not run that mode, and no
  VM test opens a file through the portal under the option yet.

## 4.15 The permissions viewer prints Nix, it changes nothing

- **What.** `flatnix permissions <appId>` lists an app's effective
  permissions with the layer each one comes from, and `--nix` prints the
  `apps.<name>.permissions` list that would change them: the user's
  current entries and, commented out, the finish-arg that revokes each
  other grant. Where each permission comes from is recorded at build time
  in the profile (`match.layerGrants`) only with
  `security.flatnix.permissionOrigins = true`.
- **Why.** Flatseal cannot list flatnix apps, and the grants it writes are
  ignored ([4.6](#46-flatpak-override-files-restrictions-only-fail-closed)).
  The keyfile that `flatnix info --show-permissions` prints says what an
  app may do but not why, so narrowing an app meant reading the Flathub
  database, the curated overrides and one's own configuration side by
  side.
- **Risk.** The command reads and prints; it writes no file and changes no
  permission, so it cannot widen a sandbox. Every change goes through the
  configuration and a rebuild, which the user makes. The snippet only
  offers revoking lines: it never suggests a grant. What it prints comes
  from the profile and the override files, which an app can influence
  only as far as it already can. Flatpak's own override files can only
  take grants away ([4.6](#46-flatpak-override-files-restrictions-only-fail-closed)).
  Grants come from an override file only from flatnix's runtimeOverrides
  directory, and only while runtimeOverrides is on: they are shown as
  rows marked `override file (at launch)`, with no revoking line, and an
  app whose own permissions reach that directory is flagged in the report
  ([4.7](#47-runtimeoverrides-experimental)). The values are printed with
  control characters escaped, and in the snippet as Nix strings in which
  `${` is escaped, so a pasted line interpolates nothing. The record of
  the layers is informational: the launcher never applies it, and a
  record that is missing or cannot be read only makes the sources
  unknown. Attribution is to the last layer that set a permission as it
  is; a permission no layer set as it is (a build-time adjustment) is
  shown as such. A grant that the user's entry repeats from an earlier
  layer is shown as the user's and gets no revoking line, so deleting it
  from the list does not take it away; the configuration guide says to
  write the revoking finish-arg instead. The record makes each profile larger by roughly the size
  of its permissions once per layer.
- **Default.** The command is installed with the other `flatnix`
  commands and runs only when called. `permissionOrigins` is off: the
  profiles are unchanged, and the command shows the sources only of apps
  with a single layer.
- **Who is affected.** Users who run the command; with the option on,
  every wrapper is rebuilt once.
- **How to decide.** Turn `permissionOrigins` on when you narrow apps and
  want to see which grants are Flathub's, flatnix's or your own. Leave it
  off to keep the profiles as small as before.
- **Recommended.** Off by default; on while you review your apps'
  permissions. A later version may let the viewer write runtime override
  files ([4.7](#47-runtimeoverrides-experimental)); it would then have to
  refuse host-escape grants as the override loader does and run outside
  every sandbox. This version does not.
- **Evidence.** [Where a permission comes from](../configuration.md#where-a-permission-comes-from);
  `launcher/src/permview.rs` and its unit tests in
  `launcher/src/permview_tests.rs` (`snippet_applies`: every revoking line,
  applied after the profile, takes away exactly its grant;
  `hostile_values_stay_inert`), `launcher/tests/permissions_cli.rs` (the
  command against a fake store and throwaway home, with an override file),
  the builder's record in `lib/mkprofile/flatnix_mkprofile/wrap.py`
  (`build_permissions`) with `PermissionOrigins` in
  `lib/tests/test_mkprofile.py`, and `eval-option-plumbing` (absent from
  every wrapper's spec by default).

## 4.16 Permission diffs in pull requests: a report, not a gate

- **What.** The optional GitHub Action
  `.github/actions/permissions-diff` builds the permissions manifest of a
  configuration at a pull request's base and head and writes the
  `flatnix-permissions-diff` result to the job summary; with
  `fail-on-widen` it fails the job when an app is new, widened, or lost
  its sandbox while its package stays installed (updates.md 2.2). A
  `baseline` input compares with a reviewed manifest in the repository
  instead, read at the base commit. The optional
  `.github/actions/permissions-diff-comment` posts the report as a pull
  request comment from a separate `workflow_run` job
  ([updates.md 2.4](../updates.md#24-in-pull-requests-to-your-configuration-github-action-optional)).
- **Why.** A configuration kept in a repository changes through pull
  requests, often a flake bump that nobody reads line by line. The
  activation notice (4.8) comes after the merge; the report shows the
  change while it can still be discussed.
- **Risk.** Building the manifest evaluates and builds the pull request's
  Nix code on the runner, and on `pull_request` the pull request can also
  change the workflow file. Its author therefore controls the job and can
  make the report say anything, or nothing: the report helps review
  honest changes and dependency updates, it does not stop a hostile one.
  Run on `pull_request_target` instead, the same code would get a write
  token and the repository's secrets; the documentation and the action's
  own description say never to do that, but the action cannot prevent it.
  The comment job does hold a write token. It reads a report that the
  pull request's code wrote, so it treats the report as untrusted data:
  it never checks out or runs the pull request's content, it validates the
  report's structure and size, it posts only on an open pull request whose
  head is the commit the first run tested, and it puts every string from
  the report inside a code block, where Markdown, HTML and `@` mentions
  are inert. A pull request author can still choose what that comment
  says about their own pull request. With `baseline`, a pull request
  cannot change what it is compared with, but anyone who can merge to the
  base branch can, so the baseline file is only as reviewed as the branch
  protection on it. A base that does not build fails the job: a broken
  base branch blocks every pull request until it is fixed. A single
  change longer than about 4000 characters (a long environment variable)
  is cut in the report and marked; the app still counts as widened, and
  `flatnix-permissions-diff` run locally shows the whole of it.
- **Default.** Off: nothing runs unless a repository adds the action.
  `fail-on-widen` is `false`, `upload-report` is `false`, no comment.
- **Who is affected.** Only repositories that add the action, and most of
  all those that accept pull requests from people they do not fully trust.
- **How to decide.** If you review your own flake bumps, the job summary
  is enough. Add the comment workflow if reviewers read pull requests
  rather than job summaries. Use `fail-on-widen`, or a team baseline with
  `CODEOWNERS` on the baseline file, when a widened sandbox must not be
  merged without a second look. Never treat a green job as proof that a
  pull request from someone else is harmless.
- **Recommended.** The action on `pull_request` with `contents: read`,
  `persist-credentials: false` on the checkout and every action of the
  job pinned to a commit; the manifest attribute (`system.build.flatnixPermissions`) as
  the configuration; the comment workflow only with the permissions it
  lists.
- **Evidence.** [updates.md 2.4](../updates.md#24-in-pull-requests-to-your-configuration-github-action-optional);
  `scripts/tests/test_permissions_diff_action.py` (the action's script on
  a throwaway repository, report validation, untrusted strings kept in
  code blocks, over-long tool output cut rather than fatal, the comment
  refused for a closed pull request, another
  commit or a malformed report); the workflow
  `.github/workflows/permissions-diff-action.yml` runs the action on a
  two-commit fixture repository (`tests/permissions-diff-action`) on
  GitHub's runner.
## 4.17 dconf defaults, locks and `migrate-path`

- **What.** With `dconf.enable = true` the launcher does what Flatpak's
  `flatpak_run_add_dconf_args` does at every launch of a GUI app. It
  reads the dconf profile and databases of the user it runs for (the
  user's own database in `~/.config/dconf/user` and the system databases
  the profile names). From them it writes two files that bubblewrap binds
  read-only into the sandbox: the default values and the locks under the
  app's own settings path (its app ID with `.` as `/`) and under the
  `paths` of its `[X-DConf]` entry, at `/etc/glib-2.0/settings/defaults`
  and `/etc/glib-2.0/settings/locks`. dconf paths are case-sensitive, and
  as in Flatpak the `migrate-path` itself gives no defaults or locks: an
  app whose settings live at `/org/gnome/calculator/` while its ID gives
  `/org/gnome/Calculator/` gets the administrator's defaults there only if
  its entry's `paths` names that path. If the entry has a `migrate-path`
  that is the app's own path (Flatpak's check: equal but for case, `-`
  and `_`, and a version number at the end), and the app has no
  `config/glib-2.0/settings/keyfile` in `~/.var/app/<appId>` yet, the
  launcher copies the user's own values under that path into that file
  once. GLib's keyfile settings backend, which GSettings uses in a
  sandbox without access to dconf, reads all three files. There is one
  switch for all apps; a CLI sandbox never gets the files.
- **Why.** Parity with Flatpak. Defaults and locks an administrator sets
  in a system dconf database then reach sandboxed apps too, and an app
  whose Flathub entry has a `migrate-path` (about a hundred do, many of
  them GNOME apps) keeps the settings it had before it was sandboxed.
  Without it these apps start with the defaults of their schemas.
- **Risk.**
  - The launcher runs unsandboxed and parses files that other programs
    write. The user's database can be replaced by any program of the
    user, including a sandboxed app with read-write access to
    `~/.config` (`home`, `xdg-config`). The dconf profile, which names
    the databases, can come from `DCONF_PROFILE` or from
    `$XDG_RUNTIME_DIR/dconf/profile`, which an app granted
    `xdg-run/dconf` can write, and it can name any file as a database
    (`file-db:`). The reader is new code (GVDB and GVariant, a port of
    GLib's and dconf's). It opens only regular files, skips files over
    32 MiB, checks every offset against the file, skips values that are
    not in GVariant's normal form (the only form dconf writes), and is
    fuzzed, also against GLib itself. It gives up, with a warning, past
    100,000 keys and directories, past 256 directory levels below a
    path, past 8 MiB of output, or past a fixed work budget; the app then
    starts without the files.
  - These limits bound less than they may seem to:
    - The work budget counts operations, not time: the items each
      lookup scans, the parents it follows, the bytes it hashes,
      compares and lists, the bytes of the values it parses, and the
      bytes of the paths the walk builds. A database built to make
      every lookup slow (all items in one hash bucket, or directories
      nested deep) uses it up in well under a second. The walk checks
      the total of all databases once per key or directory; a database
      whose own lookups pass the budget answers nothing more. One read
      that consults many databases is counted only after it ends, so a
      profile naming many such databases takes longer.
    - The output cap counts each value as it is printed, so many keys
      that share one large value in the file stop the reader after a few
      of them. It does not limit a single value: one value as large as
      the file is parsed and printed whole before the cap stops the
      walk, which takes a few seconds and, for a moment, memory many
      times the file's size (gigabytes near the 32 MiB file limit).
    - A directory listing whose names pass 16 MiB reads as empty in
      that database; a lock table whose names pass 16 MiB stops the
      reader.
    - Reading the files is not counted. Every database the profile
      names is read whole into memory at each launch, up to 32 MiB each,
      and the number of databases a profile names has no limit; a
      profile that names one large file many times can exhaust memory
      and get the launcher killed, so the app does not start.
    - A lookup that runs out of budget at the very end of the walk reads
      as an unset key, not as an error.

    So a hostile database or profile can make the launcher skip the
    files with a warning, give an app wrong defaults or locks, delay the
    launch, or use a lot of memory for a moment, up to stopping the
    launch. It cannot widen the sandbox: what it controls are defaults
    and locks inside it, which are advice to GLib (below). A program
    that can write these files can already stall or mislead the host's
    own dconf clients, which read the same files.
  - The app gets the system's defaults and locks of the paths its entry
    names, which can be any path: an administrator's settings for other
    programs are visible to it. They are defaults, not the user's
    values. The user's values only come from under the checked
    `migrate-path`. That check is only as narrow as the app ID: an ID
    with few components gives a broad path. The ID comes from the
    reviewed Flathub metadata or from the user's own `apps.<name>.appId`,
    and must have at least three components. Flatpak also copies the user's value of each single
    key `paths` names, wherever it is; flatnix only does so for keys
    below the checked `migrate-path`, so an entry cannot name another
    program's key and receive the user's value of it.
  - The values the app gets are its own settings, which it could read
    from dconf when it was not sandboxed. They can still hold private
    data (recent files, account names). In an ephemeral run
    (4.12) the data directory is new each time, so the copy is made at
    every start.
  - Locks are advice to GLib inside the sandbox, as in Flatpak: an app
    can ignore them, for example by writing its keyfile directly. They
    keep well-behaved apps in line with the administrator's settings;
    they do not contain a hostile app.
  - The keyfile is written below the app's data directory without
    following a symbolic link in any component, under a temporary name
    and moved into place without replacing what is there. An app that
    plants a file or link at that name only stops its own migration.
- **Default.** Off. Flatpak does this for every app, so parity is the
  argument for turning it on by default once it has been tested more
  widely.
- **Who is affected.** Only users who turn it on, and of their apps only
  those that use GSettings without dconf access (the keyfile backend).
  An app with dconf access (`--talk-name=ca.desrt.dconf` and the dconf
  runtime directory) keeps using dconf itself and ignores the files.
- **How to decide.** Turn it on if an administrator manages settings
  through system dconf databases, or if you move GNOME apps from
  unsandboxed to sandboxed and want them to keep their settings. Leave it
  off if neither applies, or if you do not want the launcher to read the
  dconf databases at every launch.
- **Recommended.** Off unless one of the reasons above applies.
- **Evidence.** `launcher/src/dconf.rs` (profile, sources, the engine's
  read, list and lock rules, `flatpak_dconf_path_is_similar`),
  `launcher/src/gvdb.rs`, `launcher/src/gvariant.rs` and their unit
  tests; `launcher/tests/dconf_fixture.rs` (a database `dconf compile`
  wrote, every value printed as dconf reads it; fixtures in
  `launcher/tests/fixtures/dconf`); the keyfile writer's test
  `dconf_keyfile_is_written_once_and_never_through_a_link`, the work
  budget's test `slow_databases_run_out_of_work_budget`, and the
  dry-run test `dconf_defaults_and_locks_only_when_enabled`; the fuzz
  targets `gvdb` and `gvariant_glib` ([`launcher/fuzz/README.md`](../../launcher/fuzz/README.md));
  `vm-dconf` (with the option off, no files and the schema's defaults;
  with it on, the system default and lock of the app ID's own path in
  the sandbox and none for the `migrate-path`, the user's
  value copied once and not again, the app's writes kept out of dconf).

## 4.18 Secret Service access: every unlocked password, as under Flatpak

- **What.** About 230 of the roughly 4,200 Flathub entries (about 5 %)
  grant `--talk-name=org.freedesktop.secrets`, the Secret Service API
  that GNOME Keyring, KeePassXC and KWallet serve; 2 of them own it (the
  password managers Enpass and KeePassXC). About 50 grant a KWallet name
  (`org.kde.kwalletd`, `kwalletd5`, `kwalletd6`), about 10 of them without
  the Secret Service. Of the 100 apps of the app matrix, 13 grant it,
  among them the Chromium-family browsers, Visual Studio Code, Obsidian,
  Signal and VLC. flatnix applies these grants as Flatpak does. The
  report marks every app that keeps one, from any layer, with
  `NOTE: Secret Service access (<name>=talk): can read every password
  stored in your unlocked keyrings, not only its own`, and an app that
  owns the name with `NOTE: provides the Secret Service`. The manifest
  records them as `secretService`; `flatnix info --show-permissions`
  adds the same as a comment after the permissions.
- **Why.** The Secret Service has no idea of which client stored which
  secret. A client that may talk to it can list the items of every
  collection and read the secret of each one in an unlocked collection,
  usually the login keyring, which unlocks when you log in. That covers
  the passwords, tokens and keys every other program stored there:
  browsers' cookie encryption keys, mail and chat accounts, Wi-Fi and VPN
  secrets that some desktops keep there, Git credentials. KWallet asks
  once per application before it opens a wallet, but the application
  name it asks about is the one the client sends. Apps need the grant
  to keep their own logins, which is why Flathub grants it, and taking
  it away from an app that uses it logs it out at every start or makes it
  store the password in plain text. It is a NOTE, not a CHECK: Flatpak
  gives the same access, and the service runs no code for its caller (it
  is not a host-escape name, 4.3).
- **Risk.** A compromised or hostile app with the grant reads every
  secret in your unlocked keyrings while it runs, and can change or delete
  them. A locked collection asks you to unlock it (a prompt the app can
  trigger). A sandbox does not limit this; only the service could, and
  GNOME Keyring does not. KeePassXC can ask before it hands out each
  entry when its Secret Service integration is set to confirm access.
  The keyring's own sockets (`xdg-run/keyring`: the SSH agent and the
  control socket) are a separate grant, kept read-only (6.9).
- **Default.** The Flathub grant is kept; the report says so.
- **Who is affected.** Everyone who has an app with the grant installed
  and keeps passwords in a keyring: on GNOME and KDE, nearly everyone.
- **How to decide.** Keep it for apps that log in to something and that
  you trust with all your stored passwords (a browser, a mail client).
  Revoke it from apps that do not need to store a password (a media
  player, an editor without accounts): they then fall back to their own
  storage or ask again. Apps built on libsecret can also use the Secret
  portal instead, which gives each app a secret of its own, if the host
  runs a portal backend that implements it (GNOME Keyring's does).
- **Recommended.** Revoke it per app where it is not needed:
  ```nix
  security.flatnix.apps.vlc.permissions = [
    "--no-talk-name=org.freedesktop.secrets"
    "--no-talk-name=org.kde.kwalletd6"
  ];
  ```
  Lock the keyring when you do not need it, and keep high-value secrets
  in a password manager that confirms each access.
- **Evidence.** The counts come from `db/flathub-permissions.json`
  (`sessionBus` entries) and `tests/apps/apps.json`.
  `lib/tests/test_mkprofile.py` `SecretService` (the names a grant
  reaches, wildcards included; the Flathub grant kept, recorded, revoked
  by `--no-talk-name` and added by the configuration; the report's NOTE
  lines; the launcher's list equal to the report's);
  `launcher/src/run/info.rs` `secret_service_grants_are_marked`.

## 4.19 One package per app ID

- **What.** One app ID belongs to one installed package in each list, as
  in a Flatpak installation. The lists are `environment.systemPackages`,
  one user's `users.users.<name>.packages` with that user's Home Manager
  `home.packages`, and a standalone Home Manager's `home.packages`. Two
  packages whose sandboxes get one app ID fail the evaluation, when
  `apps.<name>.appId` (or a `wrapPackage` `appId`) gives them the ID, or
  the build of the app index, when flatnix found the ID itself (a
  Flathub match, the alias table, the package's own desktop or metainfo
  ID). The message names the packages and an `apps.<name>.appId` line
  for each but one (the one whose package name is the ID's last
  component, else the first). Launcher entries that start an installed
  app under its identity (5.3), packages left unsandboxed and CLI
  sandboxes do not count. The system's list and a user's list may each
  hold one package of an app ID. Two different builds (store paths) of
  one package name (`lib.getName`) fail the evaluation already, for names
  that are probably an app's (a Flathub app's last ID component, an alias
  or an `apps.<name>` entry), since one name gives one app ID in practice;
  the message names each build's store path and an enabled
  `programs.<name>` option of that name, the usual cause (it installs a
  build of its own, such as `programs.firefox` with its policies), with
  the build it installs. Other names are left to the app index, whose
  lines then show the store paths too.
- **Why.** The app ID is the sandbox's identity: it names
  `~/.var/app/<appId>`, `$XDG_RUNTIME_DIR/app/<appId>`, the portal
  permission store's entries, `/.flatpak-info`, the desktop file alias
  and the profile that `flatpak run`, `flatnix info` and the app index
  look up. Two packages under one ID share all of that, and only one of
  them can be what a lookup by app ID finds.
- **Risk.** Before 0.4, flatnix accepted such a pair. Each wrapper ran
  its own profile, but both read and wrote one data directory (two
  versions of one browser on one browser profile, for example) and
  shared every permission granted through a portal. On NixOS
  `system-path` ignores collisions, so the system profile's
  `share/flatnix/<appId>.profile.json` was one of the two, silently: a
  lookup by app ID (`flatnix-run --show-permissions <appId>`) could
  describe the other package's sandbox. The app index recorded the ID as
  ambiguous, so `flatpak run <appId>` refused it. Home Manager's
  `home-path` failed on the colliding desktop file or profile with a
  message that did not say why.
  The check itself narrows nothing and widens nothing. Its cost is a
  configuration that built before and now fails. The evaluation check by
  package name can, in principle, stop two builds of one name whose app
  IDs the build would have told apart (a build whose desktop file has
  another ID); the way out is the same as for two packages with one
  package name: install one under a package name of its own. An app ID
  disabled with `apps.<appId>.enable = false` skips the check for a name
  whose ID the alias table knows, and for every name whose ID it does not
  know, so that an unsandboxed app never fails it. The fix that keeps both
  packages starts the second one with an empty `~/.var/app/<new ID>` and,
  for an ID that Flathub does not know, the strict profile, so it loses
  the Flathub permissions it had through the shared ID until you grant
  them with `apps.<name>.permissions`. A Flathub app installed both
  system-wide and in a user's list still shares its data directory, as
  Flatpak's system and per-user installations of one app do.
- **Default.** An error since 0.4. The 0.3.x branch only warns, from its
  release after 0.3.1 on: at evaluation for IDs the configuration sets,
  and on activation for IDs found at build time. 0.3.1 and earlier said
  nothing outside the app index's build log.
- **Who is affected.** Configurations with two builds of one app in one
  list: one app listed twice (an option such as `programs.firefox.enable`
  installs its own build, and the package is in `environment.systemPackages`
  too), two versions, a `-bin` and a source build, packages that the
  alias table maps to one Flathub app (such as several frontends of one
  emulator), and nixpkgs' `firefox` and `firefox-esr` (both have the
  package name `firefox` and match `org.mozilla.firefox`). Home Manager
  cannot install those two Firefox builds together anyway: they collide
  on `lib/firefox` without flatnix too.
- **How to decide.** Do you need both builds? If not, keep one. If you
  do, decide which one keeps the app ID (and its data and Flathub
  permissions), and give the other its own ID with the line the message
  prints. Packages with one package name need one of them installed under
  another `pname` first
  ([Two packages with one app ID](../troubleshooting.md#two-packages-with-one-app-id)).
- **Recommended.** One package per app. For a second build:
  ```nix
  security.flatnix.apps.example-editor-nightly = {
    appId = "org.example.Editor.nightly";
    permissions = [ "--share=network" ];
  };
  ```
- **Evidence.** `modules/app-index.py` (the build check and its message),
  `modules/wrap.nix` `explicitAppIdClashes` and `appIdClashMessage` (the
  evaluation check), `modules/nixos.nix` and `modules/home-manager.nix`
  (the assertions, and `environment.extraSetup` and
  `home.extraProfileCommands`, which make the profiles depend on the
  index); `modules/wrap.nix` `sameNameClashes`, `programsFor` and
  `sameNameClashMessage` (two builds of one name). Checks:
  `eval-app-id-programs` (NixOS `programs.firefox` with `pkgs.firefox`,
  Home Manager `programs.chromium` with `commandLineArgs` and
  `pkgs.chromium`, standalone and
  in a user's list inside NixOS, fail with both store paths and the
  option; the option alone, `programs.thunderbird` with
  `pkgs.thunderbird` and an app unsandboxed by its app ID do not),
  `eval-app-id-clashes` (explicit IDs fail in NixOS, a
  user's list and Home Manager, with the line that separates them;
  distinct IDs, `apps.<appId>.enable = false`, a package left unsandboxed,
  a launcher-only package, a renamed package and a system and a user
  package do not; the profiles depend on the index) and `app-id-clashes`
  (two packages that resolve to one ID at build time fail the index of
  the system, of a user and of Home Manager, and build with the printed
  line; the suggested IDs; packages named only by their store path, quoted
  attribute names, one package name twice, a launcher profile and one
  profile reached twice). nixpkgs' `firefox` with `firefox-esr` was
  checked by hand against the error, not in CI: the wrappers need both
  browsers' closures. The report's `CHECK: one app ID for several
  packages` spans all lists, so it can name a system and a user package
  that are allowed.

## 4.20 Configuration written outside the sandbox is not read

- **What.** A sandboxed app reads its configuration from
  `~/.var/app/<appId>`: its `$XDG_CONFIG_HOME` and `$XDG_DATA_HOME` point
  there, and so do the persistent directories of its Flathub entry
  (`.mozilla`, `.thunderbird`). Its `/etc` is the sandbox's own. Files that
  Home Manager's `programs.*`, `xdg.configFile`, `xdg.dataFile` and
  `home.file` write, and NixOS `environment.etc` files (the policies of
  `programs.chromium.extraOpts` and `programs.firefox.policies` among
  them), therefore have no effect on the sandboxed app. flatnix does not
  copy or link them into the sandbox. It warns at evaluation time instead
  (`warnIgnoredConfig`, on by default): the warning names each file below
  `~/.config/<name>`, `~/.local/share/<name>`, `~/.<name>` or
  `/etc/<name>` whose `<name>` is a name of a wrapped app that looks
  graphical, and leaves out a file that a grant brings to where the app
  reads it.
- **Why.** The sandbox separates an app's data from the host's as Flatpak
  does, and the same paths hold the configuration. Showing the host's
  configuration directories to every app would show it every other
  program's settings too. A file named in the configuration can be granted
  on its own, read-only, which keeps the separation. Matching by name, and
  not by a list of programs and their paths, keeps the warning generic
  (it uses the package name, `meta.mainProgram`, the last component of an
  app ID known at evaluation time and the Flathub entry's persistent
  directories).
- **Risk.** Functionality silently narrowed: the app runs with its
  defaults, and you may believe your settings apply. For managed browser
  policies the result is weaker than intended: a hardening policy, an
  extension block list or a forced setting in `/etc/chromium/policies` or
  `/etc/firefox/policies` does not reach the sandboxed browser. The
  warning can miss a file in a directory named otherwise (Thunderbird's
  `~/.thunderbird` is only found through its Flathub entry) and can name a
  file the app does not read anyway. Two kinds of file are not listed,
  since they are not settings and a grant would not make the app use
  them: placeholders (`.keep`, `.gitkeep`) and native-messaging host
  manifests (in a `native-messaging-hosts` or `NativeMessagingHosts`
  directory, such as the browser connectors GNOME and Plasma write to
  `/etc/chromium`). A manifest names a host program for the browser to
  start; inside the sandbox that program would run in the browser's
  sandbox, where a desktop's host program does not work (FAQ, "Do browser
  extensions that talk to native programs work"). The cost: a manifest
  you wrote yourself for a host program that would work inside the
  sandbox is not named either.
- **Default.** Not shown to the app; one evaluation warning lists the
  files, each once.
- **Who is affected.** Fully declarative setups: Home Manager users with
  `programs.mpv`, `programs.zathura`, `programs.qutebrowser`,
  `programs.firefox.profiles`, `programs.thunderbird.profiles` and the
  like, and NixOS hosts with browser policies.
- **How to decide.** For a file the app only reads (settings, policies),
  grant it. For files the app writes itself (a browser profile), let the
  app keep its own copy in `~/.var/app/<appId>`, or leave the app
  unsandboxed (`apps.<name>.enable = false`) if you need Home Manager to
  manage it.
- **Recommended.** Grant each file read-only where the app reads it:
  `apps.<name>.permissions = [ "--filesystem=xdg-config/<path>:ro" ];`
  (or `xdg-data/<path>`) for a file in the home, the file itself and not
  its directory, since Home Manager's links lead into the store and the
  sandbox does not show the store paths behind the links of a granted
  directory. The file is shown only once its directory exists in
  `~/.var/app/<appId>/config` (the app usually creates it on its first
  start; until then the launcher skips the grant with a warning). For `/etc`, a read-only `extraBinds` of the directory, which
  is re-created with the store files behind it (architecture.md §6.11);
  the path the app reads inside can differ (Firefox reads
  `/app/etc/firefox`, [FAQ](../faq.md#does-it-work-with-programsfirefox)).
  `warnIgnoredConfig = false` turns the warning off.
  [Troubleshooting](../troubleshooting.md#a-sandboxed-app-ignores-my-configuration)
  has examples.
- **Open decision.** flatnix could link the configured files into
  `~/.var/app/<appId>` itself (an opt-in such as
  `apps.<name>.mirrorConfig`). That would write into a directory the app
  can change, and decide for each app which files it may read. It is not
  built; the warning and the grants above are what there is.
- **Evidence.** `eval-ignored-config` (tests/eval/ignored-config.nix):
  `xdg.configFile` and `programs.mpv` into `~/.config/mpv`,
  `programs.firefox` profiles, `programs.chromium.extraOpts` into
  `/etc/chromium` are named, each file once also for an app listed twice
  (`programs.thunderbird` with `pkgs.thunderbird`), without Home Manager's
  Firefox `.keep` placeholders and a native-messaging manifest in
  `/etc/chromium`; a grant of the file or an `extraBinds` of
  `/etc/chromium` silences the warning, a grant of the directory does not;
  a command-line tool's configuration, an unsandboxed app and
  `warnIgnoredConfig = false` give none. `vm-home-manager-standalone`: of
  two Home Manager files in a test app's configuration directory, the one
  granted with `xdg-config/<path>:ro` is readable in the app's
  `$XDG_CONFIG_HOME` once its directory exists there (before, the launch
  warns and skips it), and the other is not there. Not covered by a test: that Chromium
  applies a policy bound from `/etc/chromium`.

## 4.21 Home Manager `apps` entries replace NixOS ones

- **What.** Inside NixOS, the Home Manager module's `apps` is the NixOS
  `apps` with the Home Manager entries on top (`//`): an entry of the same
  key replaces the NixOS entry as a whole, it is not merged with it.
  Evaluation warns for each such key about what the NixOS entry set and
  the Home Manager entry drops: list items (`permissions`, `extraBinds`,
  `envPassthrough`, ...) and attributes (`environment`, `limits`) the Home
  Manager entry lacks, and other settings that differ from the default
  when the Home Manager entry neither repeats nor sets them. The warning
  names the key and each lost setting.
- **Why.** Replacing keeps one rule for every field: what a user writes
  is what the user's apps get. A deep merge would need a rule per field
  (are two `permissions` lists concatenated, does a later grant undo an
  earlier revocation, which `appId` wins?), and the user could not drop a
  NixOS setting at all.
- **Risk.** Widening. An administrator's narrowing, such as
  `apps.firefox.permissions = [ "--nofilesystem=home" ]` or
  `network = "no-lan"`, is lost for a user who adds anything under
  the same key, for example `apps.firefox.extraBinds`. The administrator
  cannot prevent it: a user who controls their Home Manager configuration
  can set any `apps` entry anyway (Home Manager is not a security boundary
  against its own user).
- **Default.** Replaced, with the warning.
- **Who is affected.** NixOS hosts that set `apps.<key>` and have Home
  Manager users who set the same key.
- **How to decide.** If the NixOS settings should apply to the user too,
  repeat them in the Home Manager entry
  (`apps.<key>.permissions = osConfig.security.flatnix.apps.<key>.permissions ++ [ ... ];`).
  If the user should get other values, set them there; a scalar set in the
  Home Manager entry counts as the user's choice and is not reported, a
  list item or attribute is reported until the entry repeats it. Inside
  `mkIf`, `mkMerge`, `mkForce` (any `mkOverride`) and `mkOrder` the check
  looks at what the entry sets: a scalar under a true `mkIf` counts as set,
  one under a false `mkIf` does not. Only an entry given in another form (a
  function) counts as setting every scalar.
- **Recommended.** Repeat the NixOS settings in the Home Manager entry, as
  above.
- **Evidence.** `eval-home-manager-shadowed-apps`
  (tests/eval/ignored-config.nix): an entry that only adds `extraBinds`
  is reported with the dropped `permissions`, `appId` and `environment`
  item; one that repeats them, an explicit `appId` of the user's own and a
  key NixOS does not have are not. An entry inside `mkIf`, `mkForce` or
  `mkMerge` is reported with the dropped `network` and `appId`, unless it
  sets them. `eval-home-manager-inherit` checks that
  the entry replaces.
