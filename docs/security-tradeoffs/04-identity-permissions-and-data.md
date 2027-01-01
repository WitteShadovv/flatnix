# 4. Identity, permissions and data

Part of [Security trade-offs](../security-tradeoffs.md), which explains the
fields of each entry.

## 4.1 The Flathub database trust model

- **What.** Permissions come from `db/*.json`, a snapshot of Flathub's built
  app metadata. The scraper reads it over HTTPS from `dl.flathub.org`: the
  OSTree summary (`summary.idx` and the per-arch subsummaries) and the
  AppStream catalogue. It verifies the summary's OpenPGP signature against
  Flathub's key, which is pinned in the repository (`db/flathub.gpg`). A
  scheduled workflow refreshes the database weekly and cross-checks every added
  or changed app with Flatpak. It opens a pull request against `development`,
  which a person reviews and merges. Wrappers read the database at build time.
- **Why.** Nix builds the wrappers, so the permissions must be in the flake at
  build time. Flathub publishes them in bulk in its repository summary
  ([`db/README.md`](../../db/README.md)).
- **Risk.**
  - **What the signature covers.** Every permission. The scraper verifies
    `summary.idx` against `summary.idx.sig` with `gpgv` and the pinned key, as
    OSTree does. It needs a good signature by that primary key or one of its
    subkeys. If a signature does not match, it downloads the pair once more and
    then stops. It checks each subsummary, which carries the per-app metadata,
    against the sha256 in `summary.idx`. It refuses a summary signed earlier
    than the one the checked-in database came from, so an old signed summary
    can't roll permissions back. For a database whose meta file has no recorded
    signature, the limit is its generation time less three days. A refresh that
    fails any of this writes nothing.
  - **What it does not cover.** The AppStream objects have no checksum. They
    only feed the desktop-ID index, which maps a package's desktop and metainfo
    IDs to Flathub app IDs. A wrong mapping gives a package another app's
    entry. You rely on HTTPS to `dl.flathub.org` and on review here. The
    refresh pull request lists every changed mapping.
  - **Withheld updates.** OSTree summaries have no expiry, so the check can't
    tell whether a summary is the newest. A server or network attacker can keep
    serving a validly signed summary from after the last refresh. That holds
    back a narrowed permission or an end-of-life notice, but the database never
    goes back.
  - **Trust in Flathub's key.** The signature proves that Flathub published the
    data, not that the data is right. A compromised Flathub key or build
    infrastructure would sign whatever it publishes. The pin is in the
    repository, so changing it is a reviewed change.
  - **Key expiry.** The pinned copy of the key expires on 2027-06-14. From then
    on the weekly refresh fails and keeps the old database until a person
    updates the pin with Flathub's extended key. A new primary key or signing
    subkey fails it at once. The weekly workflow's `pinned-key` job fails from
    60 days before the expiry, so there is time to update the pin
    ([`db/README.md`](../../db/README.md#the-signing-key)).
  - **The cross-check.** The refresh reads every added app and every app with a
    changed field or commit a second time with `flatpak remote-info`. It adds
    15 fixed and 20 random apps. It uses a throwaway Flatpak installation that
    adds Flathub with the pinned key. Flatpak reads each app's commit object,
    so this catches parser errors and a summary that differs from the commits.
    It relies on the same key. An app that Flathub updates between the scrape
    and the check can't be compared and is reported, not failed. More than 2000
    changed app refs fail the refresh (`--validate-max`).
  - **Another build.** Flathub's permissions were written for the Flathub
    build, and flatnix applies them to the nixpkgs build.
  - **App IDs.** Flatpak binds an app ID to the remote that signed the app.
    flatnix can't. It adopts an ID from metainfo, desktop IDs or the alias
    table only when a second signal of the package corroborates it. It applies
    the broad grants only for a confirmed ID (4.4, 4.11).
  - **Stable only.** flathub-beta is not covered.
- **Default.** The snapshot of the flatnix revision you use
  (`security.flatnix.database`).
- **Who is affected.** Everybody. The snapshot decides the permissions of every
  matched app.
- **How to decide.** Review database changes like code, because they change
  permissions (4.8). The signature tells you that the data came from Flathub.
  Whether an app should get a permission is for you to review. Pin flatnix to a
  revision you have reviewed. Treat a change of `db/flathub.gpg` as a change of
  trust, and check the new key against a source other than `dl.flathub.org`.
- **Recommended.** Use the database of a flatnix revision you have reviewed. If
  you refresh it yourself, use `nix run .#flathub-db-update -- db --validate`,
  which verifies the signature and cross-checks every changed app, and review
  the diff.
- **Evidence.** [`db/README.md`](../../db/README.md) describes what is
  verified, the signing key and how to update the pin.
  - [`db/scrape.py`](../../db/scrape.py): `verify_signature`, `fetch_verified`,
    `check_not_older`, `key_expiry`, `load_subsummary` and `fetch_appstream`.
  - [`db/changes.py`](../../db/changes.py): the change set that the pull
    request lists and `update.sh --validate` checks. See also `db/update.sh`,
    `db/tests/validate.py` and `.github/workflows/db-update.yml`.
  - `db/tests/test_provenance.py` in the `db-units` check uses throwaway keys.
    A valid signature passes. These write nothing: a changed `summary.idx`
    (`BADSIG`, also after the second download), a missing signature, another
    key, an expired key, a subsummary the signed index does not list, and an
    older summary (also in `update.sh`'s `--prev-dir`, and against the
    generation time of a meta file without a signature).
  - The same tests check that Flathub's real key verifies a real `summary.idx`,
    and that a key that expires within the warning period fails
    `--check-key-expiry`. The change set holds every added app and every app
    with a changed field or commit. `update.sh --validate` checks all of them
    in batches and refuses more than `--validate-max`. `validate.py` adds
    Flathub with the pinned key and fails a run with too many `STALE` apps.
  - `db-consistency`, and [Distribution and
    lifecycle](../flatpak-comparison.md#4-distribution-and-lifecycle) in the
    Flatpak comparison.

  Open item in [`TODO.md`](../../TODO.md): "Verify the AppStream objects".

## 4.2 Flathub's broad grants and `warnBroadGrants`

- **What.** flatnix applies Flathub's grants as Flatpak does, including
  `filesystems=home`, `host`, `host-os` and `host-root`, and grants of the
  whole `xdg-config` (`~/.config`), `xdg-data` (`~/.local/share`) or
  `~/.local`. In the database snapshot about 1,100 apps (a quarter) have one of
  these. Two opt-in options help you find and stop them: `warnBroadGrants` (an
  evaluation warning) and `broadGrantsCheck` (a build-time check).
  `apps.<name>.acknowledgedBroadGrants` accepts a grant you reviewed.
- **Why.** flatnix gives an app about the confinement it would have as the
  Flathub Flatpak, and these grants are part of it. Most apps use them to open
  arbitrary files.
- **Risk.** The app's sandbox is no stronger than these grants.
  - Every writable one lets the app change files that unsandboxed programs run.
    `home`, `host` and `host-root` reach shell start-up files, scripts on
    `PATH`, `~/.ssh` and git settings. The whole `xdg-config`, `xdg-data` or
    `~/.local` reaches autostart entries, systemd user units, D-Bus service
    files, `.desktop` files and `~/.local/bin`. That is equivalent to running
    code outside the sandbox, as under Flatpak (6.3).
  - The host-escape filter (4.3) does not drop them. It drops a grant of one of
    those directories, but not of the base directory that holds it.
  - A read-only grant exposes every file in the tree, also keys and tokens. A
    read-only `host` or `host-root` still reaches the sockets in your runtime
    directory (6.2).
  - Without `broadGrantsCheck`, nothing stops an update that adds such a grant
    to an app you already use (4.8).
- **Default.** Applied when the app ID is confirmed. That means you set it, or
  three signals of the package name the app (4.11). An app whose ID is not
  confirmed keeps its other Flathub grants without these, and its
  `--device=all` becomes `--device=dri`. `warnBroadGrants = false` and
  `broadGrantsCheck = "off"`, so there is no evaluation warning and no
  build-time check.

  The report lists each app that keeps one under `broadGrants` and marks the
  grants:
  - `host` and `host-root`, in any mode: `CHECK: not meaningfully sandboxed`
    (6.2)
  - a writable `home`, `xdg-config`, `xdg-data`, `~/.config`, `~/.local` or
    `~/.local/share`: `NOTE: write access to your home ... can run code outside
    the sandbox (as under Flatpak)`
  - the others (read-only ones, `host-os`): `NOTE: broad Flathub filesystem
    grant`
- **Who is affected.** Users of those apps. With `broadGrantsCheck = "error"`,
  every configuration that installs one of them, until each grant is narrowed
  or acknowledged.
- **How to decide.** Read the report's `CHECK` and `NOTE` lines and the
  `broadGrants` list, and narrow the apps you do not trust.

  Set `broadGrantsCheck = "error"` if you want to decide on every broad grant
  yourself and you can read a build error where you rebuild. An unacknowledged
  broad grant of the Flathub entry that survives your `apps.<name>.permissions`
  then stops the build.
  - The check runs in the builder after the app ID is known, so it covers every
    wrapped app. `warnBroadGrants` can't see apps whose ID comes from their
    metainfo, desktop file or binary name.
  - The error names the package, the app ID, the grant, and the two lines that
    resolve it: the narrowing one and the acknowledging one.
  - It does not check a grant you add yourself, or an app that passes through
    unwrapped. A read-only grant still counts.
  - `"home"` acknowledges `home` in any mode. `"home:ro"` acknowledges only the
    read-only grant, so an update that makes it writable stops the build again.
    An acknowledgement names a Flathub filesystem key. `"xdg-config"` and
    `"~/.config"` are separate keys, as in Flatpak, and one does not cover or
    revoke the other.
  - The report shows each failing package as `error` with the build's message
    and keeps its groups, `NOTE` and `CHECK` lines and `broadGrants` entry.
  - In an unattended upgrade a failed build keeps the old generation running,
    and you may not notice that you miss the update.
- **Recommended.** Narrow an app by revoking each grant that its `CHECK` or
  `NOTE` line lists, then add back the directories it needs. For `home` that is
  `apps.<name>.permissions = [ "--nofilesystem=home"
  "--filesystem=xdg-documents" ];`, for `host` it is `"--nofilesystem=host"`.
  Each grant is revoked on its own, so `--nofilesystem=host` leaves a separate
  `home` grant in place.

  `--nofilesystem=host:reset` revokes every filesystem grant of the Flathub
  entry, also narrow ones such as the `xdg-run/gvfs` sockets that GNOME Text
  Editor uses. Add back everything the app needs and check the report
  afterwards.

  Set `warnBroadGrants = true` to see the apps at every evaluation. It only
  knows app IDs fixed at evaluation time (an `apps.<name>.appId` or a curated
  alias). If you review your updates, set `broadGrantsCheck = "error"` and
  narrow or acknowledge each app it names, for example
  `apps.gimp.acknowledgedBroadGrants = [ "host" ];`. To narrow by rule instead
  of app by app, see 4.14.
- **Evidence.** [Threat model](../flatpak-comparison.md#threat-model) and
  [Reading the report](../troubleshooting.md#reading-the-report).
  - `eval-broad-grants`: the warning, revocation, acknowledgement, and the
    options reaching the wrapper spec. The default leaves it unchanged.
  - `lib-tests` `broad-grants-check`: a real build of GNOME Text Editor, whose
    app ID the builder takes from its metainfo. Unacknowledged it fails with
    both lines. Acknowledged by app ID, narrowed or passed through it builds.
    The report keeps its groups next to the error.
  - Unit tests in `lib/tests/test_mkprofile.py`: `test_broad_filesystem_grants`
    (`--nofilesystem=host` leaves `home`, `host:reset` drops every grant),
    `HostGrants` and `BroadGrantsCheck`.

## 4.3 Host-escape grants are not taken from Flathub

- **What.** flatnix drops a fixed list of Flathub grants that run code on the
  host:
  - **Host commands**: talking to `org.freedesktop.Flatpak` (`flatpak-spawn
    --host`) or `org.freedesktop.systemd1`.
  - **Desktop shells**: desktop-shell and compositor services.
  - **File managers** whose D-Bus API runs programs or copies and moves any
    file the user can write: Nautilus (`org.gnome.Nautilus`, its
    `FileOperations2`), Nemo (`org.Nemo`) and Thunar (`org.xfce.Thunar`,
    `org.xfce.FileManager` with `Execute` and `Launch`).
  - **Terminals** whose D-Bus API runs commands: GNOME Terminal, Konsole,
    Yakuake, Ptyxis, GNOME Console, xfce4-terminal, Guake, Tilix, Terminator
    (`net.tenshu.Terminator2`) and elementary Terminal
    (`io.elementary.terminal`). Dolphin (`org.kde.dolphin`, its terminal panel)
    and Kate (`org.kde.kate`, its terminal plugin) embed Konsole's terminal
    part, whose sessions serve Konsole's `runCommand` on the app's own
    connection. A name also covers its instance names. These are KDBusService's
    `<name>-<pid>`, which Konsole, Dolphin and Kate register by default, and
    Terminator's per-display `<name><32 hex digits>` (the MD5 digest of the
    display name).
  - **Raw sockets**: the unfiltered `session-bus` and `system-bus` sockets.
    Also filesystem grants in any mode that reach these, the compositor's
    socket or the accessibility bus. These are `xdg-run/bus`,
    `xdg-run/wayland-*` and `xdg-run/at-spi`, also spelled
    `/run/user/<uid>/...`. They bypass the D-Bus proxy and the Wayland security
    context.
  - **Engines**: container and VM engine sockets.
  - **Compositor IPC sockets**, which start host programs on request:
    Hyprland's (`xdg-run/hypr`), sway's (`xdg-run/sway-ipc.*`), niri's
    (`xdg-run/niri.*`) and i3's (`xdg-run/i3`), also spelled
    `/run/user/<uid>/...`. Read-only grants are dropped too, because
    `connect()` works on a read-only bind.
  - **Files host programs run or load**: write access to these locations, or to
    a directory between one of them and its base directory, such as
    `xdg-config/systemd`. `lib/data/host-exec-locations.json` has the full list
    with the reason for each group. An absolute path in a home directory, such
    as `/home/<user>/.bashrc`, counts as its `~/` spelling.
    - autostart, systemd and D-Bus service directories, `~/.local/bin` and
      shell start-up files
    - browser native-messaging manifests and Steam's tree
    - the configuration of programs flatnix leaves unsandboxed that they run as
      code: editors and IDEs (such as `~/.config/nvim`, `~/.vim`, `~/.emacs.d`,
      `~/.config/Code`, `~/.config/VSCodium`, `~/.config/zed`,
      `~/.config/helix`, `~/.config/sublime-text` and `~/.config/JetBrains`),
      terminals, multiplexers, file managers' custom actions, window managers
      and hotkey daemons
    - Python's user site-packages (`~/.local/lib`) and `~/.cargo`
    - Nix's configuration and user profiles: `~/.config/nix`, whose `nix.conf`
      every host nix command reads, `~/.config/nixpkgs`,
      `~/.config/home-manager`, `~/.nix-profile`, `~/.local/state/nix`,
      `~/.nix-defexpr`, `~/.nix-channels` and `~/.nixpkgs`
  - **Other apps' data**: write access to all data directories (`~/.var/app` or
    `~/.var`) or to one whole (`~/.var/app/<id>`). Also to a path in one that
    is one of the locations above in that app's home. There `config/` is
    `xdg-config` and `data/` is `xdg-data`. Examples are Steam's client in
    `~/.var/app/com.valvesoftware.Steam/data/Steam` and a Flatpak Firefox
    profile in `~/.var/app/org.mozilla.firefox/.mozilla`. That app runs what is
    there with its own grants, and flatnix's Steam runs its client from Steam's
    data directory. A path below such a location that holds data, such as
    Steam's `steamapps` library, stays. Steam's client counts whole or by one
    of its own directories (`ubuntu12_32`, `ubuntu12_64`, `package`, `bin`,
    `steam.sh` and similar), wherever Steam's tree is.
  - **CLI sandbox homes**: write access to the private homes of flatnix's
    command-line sandboxes. That is `~/.var/cli`, one whole
    `~/.var/cli/<name>`, or a path in one that is one of the locations above in
    that home, such as `~/.var/cli/<name>/.bashrc`. The tool runs what is there
    with its own grants.

  A grant of a whole base directory (`home`, `xdg-config`, `xdg-data`,
  `~/.local`) is kept and reported as a broad grant (4.2).

  **Tray names.** A dropped bus-name wildcard that covers the tray names leaves
  them in place, at most at the wildcard's policy. `org.kde.*=own` becomes
  `org.kde.StatusNotifierWatcher=talk` and `org.kde.StatusNotifierItem-2-1` to
  `-2-4` `=own`. `org.kde.*=talk` becomes the watcher alone. Qt,
  KStatusNotifierItem, Chromium, Electron and Avalonia name a tray item
  `org.kde.StatusNotifierItem-<pid>-<n>`, where `<n>` counts the process's tray
  items from 1. The app runs as PID 2 in its sandbox, as under Flatpak. The
  proxy matches a wildcard only at a dot, so `org.kde.StatusNotifierItem-*`
  can't be granted and the names are listed one by one.

  **IBus.** `org.freedesktop.IBus` is not on the list. ibus-daemon owns it on
  the session bus only so that others can follow its lifetime. It serves its
  API, `RegisterComponent` included, on its own bus (`bus/server.c`).

  **What the list misses.** It names known mechanisms, so it can't be complete.
  Grants of the other names those desktop processes own on the same connection
  are narrowed at launch (4.9).

  **Kept with a `NOTE`.** Some writable grants stay although another program
  may run code from those files, because the apps that have them manage the
  files:
  - Any other path in another app's data directory. Lutris's and Bottles'
    runners, Heroic's tools and Steam's `compatibilitytools.d` are there, and
    also plain data such as saved games.
  - The homes of Snap's apps (`~/snap/<name>` and `~/.snap/data/<name>`).
  - The files of a few host tools: `~/.kube`, `~/.aws`, `~/.azure`,
    `~/.minikube`, `~/.wine`, `xdg-config/espanso`, `xdg-config/gcloud` and
    `xdg-data/umu`. With Snap's homes they are the `kept` list of
    `lib/data/host-exec-locations.json`, which says how each of them runs code.
  - A whole home directory by its absolute path (`/home/<user>`), a base
    directory in it (`/home/<user>/.config`) or a directory above it (`/home`).
    4.2 knows these grants by name only. No app in the database has one.

  **Kept without a mark.** Known examples are:
  - `xdg-config/cosmic`. The COSMIC desktop runs custom keyboard shortcuts
    stored there. About 20 apps built on libcosmic grant it because they keep
    their own settings in it, and dropping it would break those.
  - The data directories of programs you run without a sandbox, such as
    Lutris's `~/.local/share/lutris`, Heroic's `~/.config/heroic` or audio
    plugins in `~/.vst3`. A handful of apps grant one of them.
- **Why.** Each of these grants lets the app run code on the host outside any
  sandbox, or in another app's sandbox with that app's grants. A package can
  claim a Flathub identity by naming its program after the entry's command
  (4.4). Whatever the database grants that identity would then run on the host.
- **Risk.**
  - **Security.** Grants of other locations that a particular host program
    loads code from stay applied (4.2, 6.3). So do `host` and `host-root`,
    which reach the raw session and system buses (6.2).
  - **Breakage.** Apps lose features the Flathub build has. A dropped grant is
    dropped whole, so read access to the same path goes too.
    - Password managers lose browser integration, and GNOME extension managers
      stop working.
    - Backup, cleanup and Flatpak management tools can't back up or restore
      Flatpak apps' data in `~/.var/app`.
    - Steam tools such as Protontricks and ProtonUp-Qt can't install
      compatibility tools into Steam's data directory.
    - Theming tools can't write to Flatpak browsers' profiles, and a desktop
      settings backup tool can't restore `~/.cinnamon` or `~/.xfce4`.
  - **Tray.** An app that granted its tray with `org.kde.*` keeps only the
    first four tray items of its first process. An item that another process
    registers, such as a helper the app starts, has a different PID in its name
    and is refused. The kept names let the app pose as another sandboxed app's
    tray item of the same name. Under Flatpak, `org.kde.*` allows the same.
- **Default.** Dropped. The wrapper's manifest
  (`nix-support/flatnix-manifest.json`) lists them as `escapeGrantsDropped`,
  and the report marks the app `CHECK`. The tray names kept are listed as
  `escapeTrayNamesKept`, with a `NOTE`, and in the profile as `kept`
  of the wildcard's `match.dropped` entry. The writable grants kept with a
  `NOTE` are listed as `escapeGrantsKept`. They stop no build and give no
  evaluation warning.
- **Who is affected.** The report of your configuration lists the apps it
  affects. [architecture.md
  §5.3](../architecture.md#53-permission-merge-mkprofile) lists the bus names
  and locations, with examples of affected apps. These counts are from the
  database when each rule was added:
  - The desktop-shell and compositor bus names and the first set of writable
    locations cost 82 apps a grant. A later set costs 60 more apps one. It
    has native-messaging manifests, browser profiles, Steam's tree and others.
    The Flatpak, container-socket, autostart, systemd and shell cases come on
    top.
  - The editor, terminal and toolchain locations and the rule for other apps'
    data directories drop a grant of about 50 more apps. For about 20 of them
    it is `~/.var/app`, for another 20 Steam's data directory.
  - 2 apps grant Hyprland's IPC socket (`xdg-run/hypr`, one read-only), which
    matters only on Hyprland. None grants sway's, niri's or i3's.
  - 3 apps lose a file-manager name: 2 audio players' `org.xfce.FileManager`
    and a video player's `org.gnome.Nautilus`. They lose "show in folder"
    through that interface. All three keep the standard
    `org.freedesktop.FileManager1` (4.9).
  - No Flathub app grants a terminal's name, Dolphin or Kate directly. The KDE
    apps' `org.kde.*` wildcards that cover them are dropped anyway. Kate,
    Dolphin and Nautilus keep their own `<appId>.*`.
  - 1 app loses a raw-socket filesystem (a D-Bus debugger's `xdg-run/at-spi`).
    None grants `xdg-run/bus` or a Wayland socket.
  - 31 apps get the `NOTE` for grants kept, fewer than one in a hundred. Most
    of them manage games. 15 reach another app's data directory, 6 a Snap app's
    home and 13 a host tool's files.
- **How to decide.** Re-grant one only for a package you trust. For a tool that
  manages another app's data, use the narrowest path it needs. For example, use
  `--filesystem=~/.var/app/com.valvesoftware.Steam/data/Steam/compatibilitytools.d:create`
  instead of Steam's whole data directory, or `~/.var/app:ro` for a backup tool
  that only reads.

  For a grant the `NOTE` lists, ask if you use the app for those files. If not,
  revoke it, for example with `apps.<name>.permissions = [
  "--nofilesystem=~/.kube" ];`. Keep `xdg-data/umu` for a game launcher such as
  Lutris, Heroic or Bottles, which needs it for its runtime.
- **Recommended.** The default. For a tray icon that the kept names do not
  cover, grant only the tray item's name, for example `apps.<name>.permissions =
  [ "--own-name=org.kde.StatusNotifierItem-2-1" ]`
  ([troubleshooting.md](../troubleshooting.md#an-app-fails-when-it-asks-for-a-bus-name)).
  Re-grant a whole namespace such as `--own-name=org.kde.*` only for a package
  you trust, because it covers `org.kde.KWin`.
- **Evidence.** [architecture.md
  §5.3](../architecture.md#53-permission-merge-mkprofile) and [What a package
  can claim](../flatpak-comparison.md#what-a-package-can-claim).
  - Unit tests in `lib/tests/test_mkprofile.py`: `test_escape_grants`,
    `test_escape_grants_parent_directories`,
    `test_escape_grants_compositor_ipc`, `test_compositor_ipc_regrant`,
    `test_escape_grants_other_apps_data`,
    `test_escape_grants_absolute_home_spelling`,
    `test_escape_grants_absolute_never_weaker`, `test_escape_grants_kept`,
    `test_escape_grants_code_run_by_unsandboxed_programs`,
    `test_host_exec_locations_table`,
    `test_escape_grants_file_managers_and_terminals`,
    `test_escape_grants_raw_sockets`, `test_escape_grants_whole_database`,
    `test_escape_grants_keep_tray_names` and
    `test_flathub_escape_grants_cover_desktop_shells`.
  - `proxy-parity` (`tests/proxy_parity.py`): compares the bus rules with
    Flatpak's across the database. Apart from 3.1 and 4.9, these drops and the
    kept tray names are the only differences. A dropped wildcard that does not
    leave its tray names fails the check.

## 4.4 App IDs that only the package chose

- **What.** A package names its own desktop and metainfo IDs. flatnix adopts a
  Flathub entry only when a second signal of the package corroborates it
  (4.11), and never takes a Flathub app's ID as a package's own ID. Unmatched
  apps get the strict profile. flatnix also refuses these as a package's own
  ID:
  - one in the `org.freedesktop`, `org.a11y`, `org.mpris`, `org.gtk` or
    `org.flatnix` namespaces
  - one above a Flathub ID
  - one whose subtree covers a desktop shell's or compositor's bus name, or
    that lies below one (`org.gnome.Shell`, `org.gnome.Shell.Foo`,
    `org.gnome.Mutter`, `org.kde.KWin`, `org.kde.plasmashell`). The list is
    `lib/data/escape-bus-names.json`, the one 4.3 uses.

  The package then gets its next own ID, or a synthesised `org.flatnix.<pname>`
  ID. `flatnix-run` refuses an older or hand-written profile with such an ID.
- **Why.** Flatpak ties an app ID to the remote that signed the app. A Nix
  package has no such binding, so its own claims need corroboration.
- **Risk.** The app may own (and so talk to) `<appId>.*` on the session bus. At
  launch, the ID is refused while another program owns a name below it, or
  while the bus would start a host service for one.

  The launcher finds the bus's service files where the bus does, in the bus's
  order. These are the standard directories and those of the session bus
  configuration. That is `/usr/share/dbus-1/session.conf` or
  `/etc/dbus-1/session.conf` and what they include. On NixOS it includes the
  `services.dbus.packages` directories. If the bus can start a name below the
  ID but the launcher can't find or read its service file, the ID is refused
  too. These cases remain:
  - The standard directories come from the launcher's environment
    (`XDG_DATA_DIRS`, `XDG_DATA_HOME`), but the bus uses the systemd user
    manager's. If the two differ, the launcher can take a file for the one the
    bus uses when the bus uses another. It takes the bus's built-in data
    directory to be `/usr/share`.
  - A service that starts after the app, and that is not in the escape list, is
    not caught.
  - Two unmatched packages with the same `pname` share one synthesised ID, its
    data and its portal permissions.

  Heuristic matches are never adopted.
- **Default.** As described, without a switch. The launch-time checks fail
  closed. The launch stops when a session bus takes the connection but does not
  complete it (authentication, `Hello`) or does not list its names
  (`ListNames`, `ListActivatableNames`). If there is no session bus to connect
  to (no address, no socket, nothing listening), the launch goes on without
  one. The app can't reach a bus that comes up later.
- **Who is affected.** Apps without a corroborated Flathub match. The report
  marks them `CHECK`.
  - A package whose own ID lies at or below a desktop shell's name gets a
    synthesised ID, and so a new `~/.var/app/<id>`. Such packages are desktop
    components (5.1).
  - A launch can be refused when the session bus is unresponsive. The same
    happens when the host starts a name below the ID from a service file the
    launcher can't read. An unreadable file or service directory earlier in the
    bus's order, which may shadow it, has the same effect. The message names
    the bus name or the bus error.
  - An app launched while no session bus runs gets none for that run.
- **How to decide.** If an unmatched app holds data or portal permissions you
  rely on, give it a fixed ID.
- **Recommended.** An explicit `apps.<name>.appId` for unmatched apps you rely
  on. It also skips the launch-time bus checks, because the ID is then your
  choice.
- **Evidence.** [App IDs that only the package
  chose](../flatpak-comparison.md#app-ids-that-only-the-package-chose) and
  [architecture.md §5.2](../architecture.md#52-app-id-resolution-per-group).
  - `vm-strict` ("a package-chosen app ID: foreign bus names below it are
    refused", including a name that only a `services.dbus.packages` directory
    provides). It also checks that a launch with no session bus to connect to
    gets no bus.
  - `lib/tests/test_mkprofile.py`
    (`test_own_id_not_over_or_under_escape_bus_names`) and
    `launcher/src/profile_validate_tests.rs`
    (`own_ids_stay_clear_of_escape_bus_names`).
  - `launcher/src/run/busconf.rs`: the configuration reader.
  - `launcher/src/run/portal_tests.rs`: a fake session bus
    (`launch_checks_fail_closed`,
    `bus_that_never_completes_the_handshake_refuses`,
    `launch_checks_without_a_bus`) and the service-file order
    (`service_file_precedence`).

## 4.5 Sharing `~/.var/app/<id>` with a real Flatpak of the same ID

- **What.** A flatnix app matched to a Flathub entry uses the Flathub app ID.
  It shares `~/.var/app/<appId>`, the per-app runtime directories and the
  portal permission store with an installed Flatpak of that ID. An ID that only
  the package claims (no corroborated match, no `appId` setting) is refused at
  launch while a Flatpak with that ID is installed. The `flatpak` shim sends
  `flatpak run <appId>` of such an ID to the real Flatpak.
- **Why.** The two have the same identity, so they share its data.
- **Risk.** Each side can read and change what the other wrote, so a
  compromised flatnix build can affect the Flatpak's data and the other way
  round. Permissions granted through portals to one apply to the other. The
  restrictions of Flatpak's override files for the ID apply to both. The
  document portal answers from the Flatpak's metadata (6.4).

  While the `flatpak` shim is off (3.5), the autostart entries and launchers
  that the portals write for the flatnix app start the Flatpak instead. It runs
  with the Flatpak's permissions and the command and arguments the flatnix app
  chose. Those permissions can include grants that flatnix withholds (4.3). The
  shim binds these lines to the flatnix app. One installation per app, or
  another ID, removes both this route and the shared data directory.
- **Default.** Shared for Flathub-matched apps and for an explicit `appId` that
  a Flatpak also uses. Each launch, `flatnix-run --show-permissions`,
  `--file-access` and `flatnix info` (and `flatpak info` through the shim) then
  print one warning on stderr. It names the installation and what is shared.
  The output of `--show-permissions` itself is unchanged.
- **Who is affected.** Users who install the same app both through Nix and
  through Flatpak.
- **How to decide.** Install an app one way only. If you need both, give the
  flatnix one another ID with `apps.<name>.appId`. It then starts with an empty
  data directory. An ID that Flathub does not know gets the strict profile, so
  grant what the app needs with `apps.<name>.permissions`.
- **Recommended.** One installation per app.
- **Evidence.** [Same app ID as an installed
  Flatpak](../flatpak-comparison.md#same-app-id-as-an-installed-flatpak). The
  refusal and the warning are in `launcher/src/run/mod.rs`.
  - `vm-strict`: "an app ID of an installed Flatpak is refused" and "a
    Flathub-matched app next to an installed Flatpak of the same ID". The
    second app starts, uses the shared `~/.var/app/<id>` and warns once.
  - `eval-flatpak-shim`: the build warning that names DynamicLauncher apps
    while the shim is off.
  - Unit tests in `launcher/tests/run_refusals_cli.rs`, `run_info_cli.rs` and
    `shim_cli.rs`.

  Open item in [`TODO.md`](../../TODO.md): an isolation switch.

## 4.6 Flatpak override files: restrictions only, fail closed

- **What.** The launcher reads `flatpak override` and Flatseal files for the
  app ID, and the global one, at launch. It applies their restrictions, but not
  their grants.
  - A conditional permission is narrowed by what it can evaluate to. The
    override can drop conditions of the profile or make an unconditional grant
    conditional, but it never adds a condition the profile does not have.
    `devices=!all;if:all:true;` over `if:all:!has-input-device` leaves `all`
    off, where Flatpak would grant it. Removing `fallback-x11` does not widen
    `x11`. A grant of `x11` leaves `fallback-x11` as it is. In the app's own
    file it also replaces a `!fallback-x11` of the global one, as in Flatpak.
  - The X11 policy (2.1) is applied both before and after the override files.
    So the files narrow what the launch would get without them. Removing
    `wayland` does not turn the `fallback-x11` the policy made of a
    `runtimeOverrides` `x11` grant (4.7) back into `x11`.
  - A broken file stops the launch (exit 125), as in Flatpak. So does an
    unreadable one, which Flatpak would ignore.
- **Why.** An app with home access could write the user's override file and
  grant itself more.
- **Risk.** A launch can be refused because of a file you can't fix without
  `flatpak override --reset` or root. Grants you made in Flatseal have no
  effect on flatnix apps. A file with grants, such as a global Flatseal theme
  grant (`filesystems=xdg-config/gtk-3.0:ro;`), adds one warning line to every
  launch of the apps it covers.
- **Default.** As described, without a switch. When the files ask for more than
  the launch gets, the launch prints one warning, `Flatpak overrides for
  <appId> grant <list>. flatnix applies only restrictions from these files,
  which an app that can write them may have changed: to grant on purpose, use
  apps.<name>.permissions`. The list works like this:
  - It names each permission, filesystem, persistent directory, bus name, USB
    query, generic policy value (`[Policy <subsystem>]`), `[X-DConf]` key and
    environment variable the files add. It has at most ten entries and the
    number of the others. Environment and `[X-DConf]` values are not shown.
  - Control characters, format characters such as bidirectional overrides, and
    other characters that are not graphic are escaped (`\u{202e}`).
  - It leaves out a filesystem grant that a broader grant of the launch already
    gives: `home` and `~/` paths under `host`, and `~/` paths under `home`,
    each at the broader grant's mode. An `xdg-*` grant is always named, because
    where it points is only known at launch.
  - `flatnix info <appId> --show-permissions` lists them all after the
    permissions, as keyfile comments under `# Not applied: grants in Flatpak
    override files`.
- **Who is affected.** Users with Flatpak override files. Users with Flatseal
  grants see the warning on each launch until they move the grant into Nix or
  remove it from the file.
- **How to decide.** Keep override files readable, and make grants in Nix. If
  the warning names a grant that you did not make, an app that can write the
  file added it. Do not copy it into Nix.
- **Recommended.** Check a restriction with `flatnix info <appId>
  --show-permissions`, and make grants in `apps.<name>.permissions`. To silence
  the warning for a grant you want in Flatpak only, make it app-specific in
  Flatseal instead of global. This does not help when the same ID is installed
  both ways, because its app-specific file applies to the flatnix app as well.
- **Evidence.** [architecture.md
  §6.11](../architecture.md#611-hardening-beyond-flatpak-all-).
  - `launcher/tests/run_info_cli.rs`:
    `malformed_flatpak_override_fails_closed`,
    `flatpak_override_cannot_grant_through_a_conditional`,
    `flatpak_override_restriction_cannot_undo_the_x11_policy`,
    `flatpak_override_that_grants_x11_keeps_the_fallback`,
    `flatpak_override_grants_are_named_not_applied` (the warning and the list
    for filesystem, bus-name, permission and environment grants, none for a
    file with restrictions only, exit 125 for a broken one) and
    `flatpak_override_grants_warning_is_capped` (ten names and the number of
    the others in the warning, all of them in the list).
  - `launcher/src/context/tests.rs`:
    `ignored_grants_names_what_restrict_to_drops`,
    `ignored_grants_names_usb_a11y_policy_and_dconf`,
    `ignored_grants_escapes_format_characters` and
    `ignored_grants_skips_filesystems_a_broader_grant_gives`.
    `restrict_to_never_grants_*`: no permission bit is gained for any profile,
    override and outcome of the host conditions.
    `restrict_to_cannot_undo_the_x11_policy`: the same with runtime overrides
    and every X11 policy.
  - `vm-strict` ("Flatpak override files: restrictions apply, grants do not").

## 4.7 `runtimeOverrides` (experimental)

- **What.** With `runtimeOverrides = true` the launcher reads `flatpak
  override`-style files from `/etc/flatnix/overrides` and
  `~/.local/share/flatnix/overrides` at each launch. These can grant as well as
  restrict. The user directory is below the home directory of the user database
  (passwd), whatever `$HOME` and `$XDG_DATA_HOME` say. Every launch masks that
  one place, so a shell with another `$XDG_DATA_HOME` can't leave it writable
  for an app. Up to 0.3.1 the directory followed the launch's `$XDG_DATA_HOME`.
  Files left in `$XDG_DATA_HOME/flatnix/overrides` under another value are no
  longer applied, and each launch names them in a warning.
- **Why.** You can change an app's permissions without a rebuild, as with
  `flatpak override`. It is off by default because of the risk below.
- **Risk.**
  - **Grants bypass the build.** Grants from these files are made at launch.
    They bypass the host-escape filter (4.3), the report and `warnBroadGrants`.
    A file can make grants that flatnix never takes from Flathub, such as write
    access to `xdg-config/autostart`, and nothing at build time shows them.
  - **An app must not write the files.** The user directory is hidden from
    every sandbox, also below `/run/host/root` and below binds of a parent
    (`extraBinds`, cli `binds`). The parent directories that a sandbox can
    write are bound over themselves, so the app can't rename one and plant a
    fresh directory ([roadmap-v2.md §5](../roadmap-v2.md)).
  - **Limits of the mask.** It does not hold if part of the path is a symbolic
    link in a directory the app can write. The app can replace the link. An app
    with read-write `home` or `xdg-data` can also still write locations the
    host runs code from (4.2). Under `home` these are shell start-up files, for
    example. Under `xdg-data` they are `dbus-1/services`, `systemd/user` and
    `applications`. From there it can reach the override directory outside any
    sandbox.
- **Default.** Off. When it is on, the report starts with `NOTE:
  runtimeOverrides is on: ...`. The report shows the build-time permissions,
  and `flatnix info <appId> --show-permissions` shows what a launch gets.

  Below it, a second `NOTE` lists the wrapped apps that can plant a file,
  because their read-write grants reach `~/.local/share/flatnix/overrides`:
  - `home`, `host`, `host-root`, `~/.local`, `xdg-data`, `~/.local/share`,
    `xdg-data/flatnix` or its `overrides`
  - the same directories spelled as absolute paths in `/home/<user>`,
    `/var/home/<user>` or `/root`, and the directories above them (`/home`,
    `/var/home`, `/var`)
  - a read-write `extraBinds` of one of them

  `report.json` has `runtimeOverrides` at the top level and `overrideDirGrants`
  per group. An `xdg-data` grant is listed even though it reaches the directory
  only while `$XDG_DATA_HOME` is `~/.local/share`. The second `NOTE` can't see a
  home directory outside these places, or a symlink that leads into the
  directory.

  It covers sandboxed GUI apps. A CLI sandbox (`security.flatnix.cli`)
  can plant a file too. It needs a read-write `binds` entry of one of these
  directories, or one of them as its project. The report's CLI section lists
  each `bind ... rw`.
- **Who is affected.** Only users who turn it on.
- **How to decide.** Turn it on only if no sandboxed app you distrust has
  read-write `home` or `xdg-data`. With it on, the report's second `NOTE` lists
  those apps.
- **Recommended.** Leave it off. If you turn it on:
  - Narrow every app the second `NOTE` lists that you do not trust. Use
    `apps.<name>.permissions = [ "--nofilesystem=host" "--filesystem=home:ro"
    ]`, plus `--nofilesystem=host-root` for an app with `host-root`, or a
    narrower grant.
  - Do not give CLI sandboxes read-write binds of these directories.
  - Check an app's effective permissions with `flatnix info <appId>
    --show-permissions`.
- **Evidence.** [roadmap-v2.md §5](../roadmap-v2.md) ("Limit of the mask").
  - `vm-strict` ("runtime overrides: user files apply, bad ones abort",
    "runtime overrides: a home app cannot see or write the directory"). The
    second also tries to rename each parent and to write through a writable
    `/run/host/root`.
  - `report-runtime-overrides`: both `NOTE`s with it on, neither with it off.
  - `lib/tests/test_mkprofile.py`: `RuntimeOverridePlanters`.
  - `launcher/src/run/exports.rs`: `hidden_dirs_pin_their_writable_parents` and
    `hidden_dirs_stay_hidden_below_host_root`.
  - `launcher/src/run/refusal_tests.rs`:
    `hidden_dir_parents_pinned_below_parent_binds`,
    `missing_hidden_dirs_are_created_when_the_sandbox_could_create_them`,
    `override_and_flatpak_dirs_hidden_whatever_xdg_data_home`,
    `runtime_overrides_read_below_the_passwd_home_only` and
    `var_dirs_below_the_passwd_home_hidden_whatever_home`.
  - `launcher/tests/run_info_cli.rs`:
    `runtime_overrides_below_xdg_data_home_are_not_applied`.
  - `launcher/tests/run_refusals_cli.rs`:
    `extra_bind_of_a_parent_masks_the_override_dir`,
    `cli_bind_of_a_parent_masks_the_override_dir` and
    `cli_project_root_never_shows_a_hidden_dir`.
  - `launcher/src/run/cli.rs` (`c1_refusals`) and `launcher/src/overrides.rs`
    (`refuses_a_directory_others_can_write`).

## 4.8 Permission changes on update: shown, not prompted

- **What.** An app's permissions follow the Flathub database and nixpkgs, so
  updating flatnix (a flake bump) can change them. flatnix shows the change and
  does not ask:
  - Each generation records its sandboxes in a manifest, and activation prints
    the apps whose sandbox the new generation widens or narrows.
  - `flatnix-permissions-diff` compares any two generations.
  - An optional baseline (`permissionChanges.baseline`) warns, or fails the
    evaluation, when an app's Flathub permissions changed.
  - The optional `broadGrantsCheck = "error"` (4.2) fails the build of any app
    that gains a broad filesystem grant you have not acknowledged. It does not
    matter how the builder found the app ID.
  - The report shows the database's generation date, and evaluation warns when
    it is more than `databaseMaxAgeDays` older than nixpkgs.
  - When Flathub renames an app (end-of-life rebase), `~/.var/app/<old>` moves
    to the new ID at the first launch. A symlink stays behind. Nothing moves if
    a real Flatpak of the old ID is installed.
- **Why.** Flatpak asks "Proceed?". A declarative switch has no point at which
  to ask.
- **Risk.**
  - The activation notice never stops a switch. An app can gain permissions if
    nobody reads it.
  - The baseline covers only the Flathub layer of the apps it lists. It does
    not cover your own `apps.*` settings, new apps or flatnix's policy layers.
  - `broadGrantsCheck` covers new apps too, but only broad filesystem grants. A
    new bus name, device or socket passes it.
  - The manifest in `/etc` is world-readable, as are the profiles and the
    store.
  - The age check needs a reference date. A non-flake nixpkgs evaluated purely
    gives none, and then nothing is checked.
  - Two packages of one renamed app with different pinned IDs can end up
    sharing one data directory.
  - An app that an update leaves unsandboxed (5.1, 5.6) drops out of the
    manifest. The notice and `flatnix-permissions-diff` show it as `SANDBOX
    REMOVED`, and `--exit-code` counts it ([updates.md
    2.2](../updates.md#22-on-activation-and-on-demand)). The report lists it.
    For 5.6 the report marks it `CHECK`, and evaluation warns when a package
    attribute is the cause.
- **Default.** `permissionChanges.onActivation = true` (a notice on every
  switch), no baseline, `broadGrantsCheck = "off"`, `databaseMaxAgeDays = 90`,
  migration on.
- **Who is affected.** Everybody who updates, and most of all configurations
  that update unattended (CI, auto-upgrade).
- **How to decide.** If nobody reads the activation output, set a baseline with
  `baselineCheck = "error"`. A Flathub permission change then stops the update
  until someone reviews it. `broadGrantsCheck = "error"` stops it only for a
  new broad filesystem grant, the most dangerous kind of change, but for every
  app, also those you install later. If you pin flatnix on purpose,
  `databaseMaxAgeDays = null` turns off the age warning.
- **Recommended.** Keep the defaults and update the flatnix input together with
  nixpkgs. Before switching, compare with `nixos-rebuild build &&
  flatnix-permissions-diff /run/current-system ./result`. For unattended
  updates, set `permissionChanges.baseline` with `baselineCheck = "error"`. If
  you review updates, also set `broadGrantsCheck = "error"` (4.2). To keep a
  renamed app's old ID and data, pin `apps.<name>.appId` to the old ID on every
  package that provides it.
- **Evidence.** [updates.md](../updates.md) (§1 age, §2 permission changes, §3
  end-of-life and data migration) and [Distribution and
  lifecycle](../flatpak-comparison.md#4-distribution-and-lifecycle) in the
  Flatpak comparison. Checks: `eval-updates` and `permission-changes`. Tests:
  `launcher/src/permdiff.rs`, `launcher/tests/permissions_diff_cli.rs`,
  `launcher/src/run/appdata.rs` and `UpdateTrust` in
  `lib/tests/test_mkprofile.py`. For `broadGrantsCheck`, see 4.2.

## 4.9 Grants of names that share a desktop shell's connection are narrowed

- **What.** Some desktop shells and compositors serve several well-known names
  on one D-Bus connection, including names that 4.3 never takes from Flathub. A
  session-bus `talk` or `own` grant of one of their other names is lowered to
  `see`. Call and signal rules for that service's own object paths are added.
  This is stricter than Flatpak, which passes the grant to the whole
  connection. It applies whoever wrote the grant, and covers:
  - gnome-shell with mutter, kwin_wayland, plasmashell and cinnamon with
    muffin. Examples are `org.gnome.Mutter.IdleMonitor`,
    `org.freedesktop.ScreenSaver` and `com.canonical.Unity` on Plasma,
    `org.freedesktop.Notifications` on Plasma and Cinnamon,
    `org.cinnamon.ScreenSaver` and `org.kde.kglobalaccel`.
  - the file managers Nautilus, Nemo, Thunar and Dolphin, which serve
    `org.freedesktop.FileManager1` on the connection of their own name (4.3). A
    grant of `FileManager1` reaches only `/org/freedesktop/FileManager1`
    (`ShowItems`, `ShowFolders`, `ShowItemProperties` and the standard
    interfaces), whichever program owns it.

  The app's implicit `--own=<appId>.*` can't be narrowed. An app ID that covers
  one of these names, or lies below one of the shells' own names, is refused at
  launch.
- **Why.** xdg-dbus-proxy applies talk rights to a whole connection, so a grant
  of one name would cover the rest of the shell's connection. 4.3's filter only
  removes grants of the shell's own names, and only from Flathub.
- **Risk.**
  - **The table can't be complete.** It lists known processes (versions read in
    architecture.md §6.7). It does not cover another shell, or a plugin that
    registers a name inside one of these processes.
  - **Functionality.** An app reaches only the service's objects, not other
    objects of the process. A grant of a wildcard above one of these names
    (`org.freedesktop.*`, `org.gtk.*`) is lowered as a whole. It loses `talk`
    to every other name it covers, and the launcher warns. `own` of one of
    these names becomes `see`. An app whose ID covers one of these names (for
    example `org.kde.klipper`) does not start (exit status 126) until it gets
    another `apps.<name>.appId`.
  - **`FileManager1` on Nautilus.** An app can still make the host file manager
    parse files it names. Nautilus activates a regular file passed to
    `ShowFolders`, or the parent of a URI passed to `ShowItems` when that
    parent is a regular file (`file:///…/a.zip/x`). It shows the file's folder
    and, in browse mode, activates the file (`src/nautilus-freedesktop-dbus.c`,
    and `handle_regular_file_if_needed` in `nautilus-window-slot.c`). If the
    file is an archive whose default handler is Nautilus itself
    (`nautilus_mime_file_extracts`), that extracts it into its folder. This is
    the case on GNOME without an archive manager.

    So if an app can write an archive somewhere on the host, the host's archive
    libraries (gnome-autoar, libarchive) parse it outside any sandbox. The
    extracted files are written next to it. An app can also name an archive
    that is already on the host, outside its grants. It is then extracted into
    a directory the app itself can't write.

    Flatpak passes the same calls. xdg-dbus-proxy filters by method and object
    path, not by argument, and both `ShowFolders` and `ShowItems` reach this
    path. The only narrower rule is no `FileManager1` at all, which would break
    "show in folder" in about 95 apps. To avoid it for one app, remove the
    grant (`apps.<name>.permissions = [
    "--no-talk-name=org.freedesktop.FileManager1" ]`). If an archive manager
    such as File Roller is the default handler, it opens the archive on the
    host and Nautilus does not extract it.
- **Default.** On, for every app and whoever wrote the grant (Flathub,
  `apps.<name>.permissions`, override files), whichever process owns the name
  at run time.
- **Who is affected.** In the database about 560 apps have a grant that is
  narrowed. The most common are `org.freedesktop.Notifications` (about 390),
  `org.freedesktop.ScreenSaver` (about 115), `org.freedesktop.FileManager1`
  (about 95) and `org.gnome.Mutter.IdleMonitor` (about 30).
  - Notifications, idle inhibition, idle time, global shortcuts and the other
    services keep working, because their clients call the service's own
    objects. An app that used another interface of the shell through such a
    name stops working there (`AccessDenied`).
  - About 95 apps have a narrowed grant of `org.freedesktop.FileManager1`,
    about 60 of them with no other narrowed grant. Most are browsers and chat
    clients with "show in folder". One file manager that owns `FileManager1`
    keeps only `see` of it and can no longer serve it to other programs.
  - No app has a wildcard above one of these names, and no Flathub app ID is
    refused. One app's `org.Cinnamon` grant is removed by 4.3.
- **How to decide.** Keep the default. Grant the whole connection only to an
  app you trust as much as the shell itself, by granting the shell's own name,
  for example `apps.<name>.permissions = [ "--talk-name=org.kde.plasmashell"
  ]`. That is a 4.3 host-escape grant. Replace a wildcard such as
  `org.freedesktop.*` with the names the app needs.
- **Recommended.** The default. There is nothing to configure.
- **Evidence.** [architecture.md §6.7](../architecture.md#67-d-bus-proxy) has
  the table, with object paths and sources.
  - `launcher/src/run/proxy.rs` `SHARED_CONNECTIONS` and its unit tests:
    `shared_connection_grants_reach_only_their_service`,
    `shared_connection_grants_keep_their_signals`,
    `shared_connection_explicit_and_unrelated_grants_unchanged`,
    `shared_connection_wildcards_lowered`, `shared_connection_table` and
    `app_id_covering_a_shared_connection_is_refused`.
  - `vm-sockets` ("session bus: names on a desktop shell's connection reach
    only their objects"): the launcher's proxy against a host process that owns
    such names on one connection, by the granted and by the unique name.
  - `proxy-parity` accepts these narrowed grants, and no other change, as a
    difference from Flatpak's proxy rules.
  - Runs of xdg-dbus-proxy 0.1.9 against the same kind of service showed that
    the services' own signals still arrive and those of other objects do not.

## 4.10 Apps that Flathub rebased: the package's ID wins

- **What.** Flathub's `eolRebase` points an end-of-life app ID to another ID,
  both for renames and for apps that another program supersedes.
  - A package that matches the old ID keeps it, with the old entry's
    permissions and `~/.var/app/<old>`. The report notes where Flathub points.
  - A package that matches the new ID and itself declares the old one is a
    rename. It declares it with metainfo `<replaces>` or `<provides>`, a
    launchable, or a desktop file under the old name. It gets the new ID, and
    its data in `~/.var/app/<old>` moves at its first launch.

  Pin either ID with `apps.<name>.appId`.
- **Why.** The database does not say whether a rebase is a rename. Taking the
  new ID would run a superseded program under its successor's ID, with the
  successor's permissions and data directory. The session-bus proxy allows
  GApplication and MPRIS bus names only below the app ID. A renamed app whose
  package still uses the old ID in its own code would lose them.
- **Risk.** The old entry's permissions are frozen at end-of-life. If the
  program needs a grant that only the new entry has, add it with
  `apps.<name>.permissions`. If the new entry dropped a grant, the app keeps
  it. A rename to a package version that does not declare its old ID moves no
  data. The app starts with an empty `~/.var/app/<new>`, and the old directory
  stays where it was.
- **Default.** As described, without a switch.
- **Who is affected.** Packages whose Flathub match has an `eolRebase`. The
  report marks them `NOTE: Flathub moved <old> to <new>`. When a package update
  changes the ID, the permission-changes summary (4.8) lists it.
- **How to decide.** If the new ID is the same program and the package version
  you run uses it, pin the new ID. A pinned ID does not move data, so move
  `~/.var/app/<old>` yourself if you want to keep it.
- **Recommended.** The default. Review the app's permissions when the report
  shows the note.
- **Evidence.** [updates.md
  §3](../updates.md#3-end-of-life-apps-and-renamed-apps) and
  `Database.eol_identity` in `lib/mkprofile/flatnix_mkprofile/appid.py`.
  `EolRebaseIdentity` in `lib/tests/test_mkprofile.py` uses real database
  entries: superseded apps, renamed apps whose package still ships the old ID,
  a declared rename, and a successor that declares nothing.
  `launcher/src/run/appdata.rs` holds the migration tests. No VM test launches
  a rebased app.

## 4.11 A Flathub ID the package ships: what corroborates it

- **What.** A package gets a Flathub app's identity and permissions from
  strings it controls. So flatnix counts the signals that name the app, each
  once (architecture.md §5.2, *Corroboration* and *Confirmed IDs*):
  - `id`: one of its metainfo, launchable, provides or desktop IDs is the
    app's, directly or through a curated `byDesktopId` alias.
  - `program`: one of its program names (desktop `Exec` programs, `bin/*`,
    `meta.mainProgram`) names the app. It is the app's command, a binary the
    desktop-ID index lists for it, the last component of its ID, or a curated
    `byBinary` alias.
  - `pname`: its Nix package name is a curated `byPname` alias of the app, or
    one of those names.
  - `homepage`: its `meta.homepage` is the homepage Flathub lists.

  Names are compared without case, a leading `.`, wrapper and launcher
  suffixes, and word separators, so `orca-slicer` is `OrcaSlicer`.

  Two signals adopt the match: the one that found it and one more. One signal
  alone adopts nothing, and the match stays a candidate in the report. Three
  signals *confirm* it, as does an `apps.<name>.appId` you set. An adopted but
  unconfirmed match keeps its Flathub permissions except the broad ones:
  - `home`, `host`, `host-os`, `host-root`, `host-etc`, `xdg-config`,
    `xdg-data`, `~/.config`, `~/.local` and `~/.local/share` in any mode
  - `--device=all`, which becomes `--device=dri`
- **Why.** The ID, the program names and the package name are the package's own
  claim. Without a second signal, any package that ships
  `com.visualstudio.code.desktop`, or that is named like a curated alias, would
  get that app's identity. Two signals are easy to imitate. A package can ship
  a Flathub app's desktop file and name its program after the app's command.
  Without the third signal it would get that app's write access to your home
  directory. It could then plant code in `~/.config/nvim`, `~/.bashrc` or an
  autostart entry.

  In the database snapshot about 1000 Flathub apps grant `home` or `host`
  writable and about 800 `--device=all`. About 1700 (two in five) have at least
  one of the withheld grants.

  Package names, homepages and program names that differ only in spelling
  count. Without them, apps such as ProtonUp-Qt and OrcaSlicer would get a
  synthesised ID and the strict profile.
- **Which signals count as independent.** Each signal is a separate field that
  someone sets on its own. The IDs and program names come with the upstream
  sources. The package name and homepage are written in the Nix expression. Any
  three of the four include one from the Nix expression. A desktop file and a
  binary name in a tarball are not enough for the broad grants. A `pname` alias
  and a program of the same name count twice, because the packager chose one
  and upstream the other.
- **Risk.**
  - All four signals come from the package. A package written to pose as an app
    can set all four and get the app's identity and broad grants. It then has
    to make the claim in the Nix expression, where a reviewer reads it.
  - Some forks, plugins and launchers ship another app's desktop file and
    program name under their own package name and homepage. They do not get
    that app's home or host access.
  - The curated alias table says which package names belong to which app. It
    does not check that a package with that name is that program.
  - The grants that let an app run code on the host are never taken from
    Flathub (4.3), whatever the match.
  - A real app whose package differs from Flathub's in two of the four fields
    loses its broad grants until you confirm it. It may not open files outside
    the directories it keeps. This happens when its programs and package name
    are named after the project and its homepage is another URL.
- **What an unconfirmed match still keeps.** Only the grants listed under What
  are withheld. A package that two signals tie to a Flathub app still gets that
  app's other grants, also sensitive ones. In the database snapshot (about 4200
  entries), about 400 entries ask for at least one of these:
  - `--device=input`, raw keyboard, mouse and controller input (about 50)
  - the `ssh-auth` socket, which lets the app use your SSH keys through the
    agent (about 90), and the `gpg-agent` socket (about 30)
  - credential paths: `~/.ssh` (about 10), `~/.gnupg` (about 15), `~/.kube` and
    `~/.aws` (fewer than 5 each) and `xdg-run/keyring` (about 30). The first
    two are read-only, because a writable grant is dropped as a host escape
    (4.3).
  - `~/.var/app` or a directory in it, which holds other apps' data (about 90),
    without the parts that are host escapes (4.3)
  - `/media`, `/run/media` (about 150 each) and `/mnt` (about 70): removable
    and mounted drives
  - `--device=kvm` and `--device=usb` (one or two apps each)

  It is not decided whether these should need a confirmed ID too. If an app you
  do not trust asks for one, revoke it in `apps.<name>.permissions` (for
  example `"--nosocket=ssh-auth"`) or pin the strict profile's ID with
  `apps.<name>.appId`.
- **An entry keyed by app ID applies to every package with that ID.** An
  `apps."<appId>"` entry (architecture.md 5.9) applies to every package whose
  resolved ID is `<appId>`. That can be one that two signals tie to that
  Flathub app, confirmed or not, or one whose own, non-Flathub ID it is (4.4).
  It can also be one that declares `<appId>` as its old ID
  ([updates.md 3](../updates.md#3-end-of-life-apps-and-renamed-apps)).
  So a package that poses as the app also gets the settings you gave the real
  app there. Its `permissions` merge after the `nix-unconfirmed-id` layer, so a
  grant you gave there is not withheld. Key per-app settings that add access by
  package name (`apps.<pname>`), which only that package matches.
- **Default.** Two signals adopt, three confirm. There is no global switch. The
  report marks each unconfirmed app that lost a grant with `CHECK: app ID <id>
  not confirmed (<method> match, signals: <list>, but 3 needed): broad grants
  withheld: <grants>. If this package is <id>, confirm it with
  apps.<name>.appId = "<id>";`. When `--device=all` was withheld it adds
  `--device=all became --device=dri (the GPU only): game controllers and other
  input devices may stop working until the app ID is confirmed.`. For a
  `flatnix.lib` call it names the function's argument, for example `the
  flatnix.lib.wrapPackage argument appId = "<id>";`. The manifest has
  `identitySignals`, `identityConfirmed` and `identityWithheld`.
- **Who is affected.** Earlier releases adopted an alias hit without a second
  signal and kept the broad grants of every match. An app that only an alias
  names now gets the strict profile. One that two signals name loses its broad
  grants. The app matrix measured 80 of Flathub's 100 most installed apps. 4 of
  them lose a grant: 3 their `host` grant (one read-only) and 3 `--device=all`.
  None lost its match ([confinement.md](../confinement.md)). Apps that need
  every device node, such as emulators that read game controllers, need a
  confirmed ID.
- **How to decide.** Check whether the matched ID is the app you installed. The
  report shows the ID, `method` and the signals for every group.
  - If it is, and you want it to have Flathub's broad grants, set the line its
    `CHECK` gives, for example `apps.example-editor.appId =
    "org.example.Editor";`.
  - If it is not, pin another ID or the strict profile's synthesised one with
    `apps.<name>.appId`.
  - You can also leave the ID unconfirmed and grant only what the app needs,
    for example `apps.<name>.permissions = [ "--filesystem=xdg-documents" ];`.

  An `acknowledgedBroadGrants` entry accepts a grant. It does not confirm an
  ID.
- **Recommended.** The default. Confirm the IDs of the apps you know need their
  broad grants, after checking that the package is the app.
- **Evidence.** The code is in `lib/mkprofile/flatnix_mkprofile/appid.py`
  (`SIGNALS`, `CONFIRMING_SIGNALS`, `_resolve`) and `unconfirmed_id_layer` in
  `wrap.py`. Tests in `lib/tests/test_mkprofile.py`:
  - `IdentitySignals`: each step, alias hits by package name, desktop ID and
    binary, and overrides.
  - `UnconfirmedIdGrants`: every gated grant in any mode, conditional devices,
    a grant the user gives again, and the report line.
  - `PosingAsAFlathubApp`: a package that ships `dev.zed.Zed.desktop` and a
    `zed` program gets the ID but not `home`. With `appId` or three signals it
    keeps it.
  - `test_corroboration_homepage_and_spelling`, and `RealPackageIdentity`
    (ProtonUp-Qt, OrcaSlicer and others with the real database).

  The app matrix (docs/app-matrix.md) checks the app IDs of the 1000
  most installed Flathub apps.

## 4.12 Ephemeral runs keep portal documents and grants

- **What.** `flatnix-run --ephemeral <appId>` and `apps.<name>.ephemeral =
  true` give an instance a fresh, empty `~/.var/app/<appId>`. It is kept in
  memory in the instance's private directory under `$XDG_RUNTIME_DIR` and
  deleted when the instance exits. Only that directory is replaced. Everything
  else is real and stays:
  - documents the app opens through the document portal or the file chooser
  - the paths of its filesystem grants
  - portal permissions stored for its app ID
  - secrets in a keyring
  - anything sent over the network
- **Why.** The data directory is where an app keeps its history, caches,
  sessions and configuration. Replacing it gives a clean run without changing
  the app's permissions. The document portal and filesystem grants hand the app
  real files. Without them it could not edit anything.
- **Risk.**
  - An ephemeral run does not contain an app any better than a normal run. The
    app has the same permissions and can change the same files outside its data
    directory. It can leave traces in the portal permission store, in the
    keyring and, until logout, in `$XDG_RUNTIME_DIR/app/<appId>`.
  - The data is in memory. An app that writes a lot can fill the runtime
    directory, whose size is limited (by default about a tenth of the RAM).
    Other programs of the session then fail to create files there.
  - A launch is refused while an instance of the same app runs in the other
    mode. The two would share D-Bus names and runtime files, and a launch could
    open in the other instance. Two launches at the same moment are not
    serialised.
  - The check covers launches through `flatnix-run` only. A D-Bus activation or
    `Activate`/`Open` call on a name that a running ephemeral instance owns
    opens in that instance, and nothing it writes is kept.
- **Default.** Off. `--ephemeral` affects one launch, and
  `apps.<name>.ephemeral` every launch of that app.
- **Who is affected.** Only users who turn it on.
- **How to decide.** Use it to try an app, to open something once without
  history or caches, or to start an app with its default configuration. To keep
  an app you do not trust away from your files, narrow its permissions instead
  ([Narrowing broad grants](../configuration.md#narrowing-broad-grants)). Set
  `limits.memoryMax` for an app that caches much. It also limits the memory its
  ephemeral data uses.
- **Recommended.** Off. Use `--ephemeral` for single runs.
- **Evidence.** [Ephemeral runs](../configuration.md#ephemeral-runs) and
  `launcher/src/run/ephemeral.rs`. The mode check is `mode_conflict` in
  `launcher/src/run/instance.rs` (unit test
  `running_instances_and_mode_conflicts`). The tests are the dry run
  `ephemeral_data_directory` in `launcher/tests/run_refusals_cli.rs` and
  `vm-process`, subtest "an ephemeral run leaves nothing behind". It checks
  `~/.var/app/<appId>` and the instance directory after exit, and the mode
  refusals. No test uses the document portal in an ephemeral run.

## 4.13 Source provenance is the package maintainers' claim

- **What.** The report shows `provenance=source`, `binary` or `unknown` for
  every app. It comes from the package's `meta.sourceProvenance` (the
  `lib.sourceTypes` `fromSource`, `binaryNativeCode`, `binaryBytecode` and
  `binaryFirmware`). An app gets `NOTE: binary app (<types>) with broad grants:
  <grants>` when its package lists a binary type and it keeps a broad Flathub
  grant or a `host` or `host-root` grant. `report.json` has the same as
  `provenance` and `sourceProvenance` per group. The profile
  (`match.sourceProvenance`) and the permissions manifest record the package's
  values when it sets them.
- **Why.** Some apps are built from a binary that nixpkgs downloads, such as a
  vendor's release, a `.deb`, an AppImage or a JAR. No one built that code from
  source in nixpkgs, and with a broad grant it reaches your files. Knowing
  which apps these are helps you decide which grants to narrow first.
- **Risk.** Package maintainers set `meta.sourceProvenance` by hand, and
  flatnix does not verify it.
  - A package can be marked `fromSource` and still fetch binaries during its
    build or bundle prebuilt libraries.
  - Most packages do not set the attribute. They show `unknown`, which can mean
    either.
  - A package that lists several types, one of them binary, shows `binary`. A
    value that is not a source type makes the result `unknown`.
  - nixpkgs only checks the attribute's type when `config.checkMeta` is set. So
    the builder keeps only the four `lib.sourceTypes` names and records any
    other value as an empty string. The package's own text never reaches the
    report, the profile or `flatnix-permissions-diff`, where it could pose as a
    report line or a `CHECK`.
  - Only the wrapped package's own `meta` is read. An app of another package
    inside an aggregate (a `buildEnv`, a `symlinkJoin`) shows `unknown`.

  The attribute changes nothing in the sandbox.
- **Default.** On, because it only adds a column and a `NOTE`. There is no
  build check for binary apps. `flatnix-permissions-diff` never counts a change
  of the field as a widening. It compares a baseline without the field (written
  by an older flatnix) as before, and a package that drops the attribute shows
  as `-> (unset)`.
- **Who is affected.** Everyone who reads the report.
- **How to decide.** For an app with the `NOTE`, ask whether it needs the
  grant. Narrow it with `apps.<name>.permissions` ([Narrowing broad
  grants](../configuration.md#narrowing-broad-grants)). `broadGrantsCheck =
  "error"` (4.2) makes every unacknowledged broad Flathub grant fail the build,
  binary or not. Do not read `source` or `unknown` as a reason to trust an app
  with a broad grant.
- **Recommended.** Read the `NOTE`s and narrow the grants of binary apps that
  do not need them.
- **Evidence.** The code is `source_provenance` and
  `Plan.group_source_provenance` in `lib/mkprofile/flatnix_mkprofile/wrap.py`,
  and `binary_broad_note` in `lib/mkprofile/flatnix_mkprofile/cli.py`.
  - `lib/tests/test_mkprofile.py` `SourceProvenance`: the mapping, the column,
    the `NOTE` and when it is absent.
  - The `lib-tests` check `source-provenance`: a package marked
    `binaryNativeCode` with Flathub's `host` grant gets the `NOTE`, and the
    profile and the manifest record the values. A `fromSource` package and one
    without the attribute do not get it.
  - Both also feed in values with a newline, an escape character and a bogus
    `shortName`.
  - `launcher/src/permdiff.rs`: `source_provenance_is_never_a_widening` (an old
    manifest without the field compares cleanly) and
    `source_provenance_never_shows_package_text`.

## 4.14 Narrowed broad grants (`strictness = "narrowed"`)

- **What.** `security.flatnix.strictness = "narrowed"`, or
  `apps.<name>.strictness = "narrowed"` for one app, replaces broad filesystem
  grants of an app's Flathub entry (4.2) by narrow ones. The rules are a
  curated table, `lib/data/narrowing.json`, keyed by grant and never by app.
  - `home`, `host` and `host-root` become `xdg-documents` and `xdg-download` in
    the grant's own mode. The app opens every other file through the
    FileChooser portal, which hands it the file through the document portal.
  - `host-os` and the whole `xdg-config`, `xdg-data`, `~/.config`, `~/.local`
    and `~/.local/share` have no rule and are kept. Apps read programs,
    settings and shared data there that the portal does not replace.
  - A grant that you add in `apps.<name>.permissions` or list in
    `apps.<name>.acknowledgedBroadGrants` is never narrowed.
  - If `apps.<name>.permissions` sets the grant's key itself, by granting it
    again (`--filesystem=home:ro`) or revoking it (`--nofilesystem=home`), that
    setting decides. The rule adds no replacement directories on top of it.

  **The portal signal.** A rule applies only when one of the app's programs, or
  a library or plugin it loads, has the client code of
  `org.freedesktop.portal.FileChooser`. GTK 3 and 4, Qt's `xdgdesktopportal`
  platform theme, Chromium and Electron have it. The search is the one the X11
  policy uses for Wayland support.

  A Python or JavaScript GTK app loads GTK only through its GObject
  introspection typelib. So for this signal the search also reads typelibs
  (`*.typelib`) and follows the library each one loads. It looks in every store
  directory under `lib/` that an app's wrapper names, such as the entries of
  `GI_TYPELIB_PATH`. It leaves out directories of the wrapper's own package. It
  follows only absolute store paths, the form nixpkgs writes into typelibs.
  Typelibs have their own limits (128 per directory, 16 MiB each, 8 libraries
  each), and real ones are far smaller. The X11 policy's search does not read
  typelibs.
- **Why.** About a quarter of Flathub's apps have one of these grants. Many use
  it mainly to open and save files the user picks, which the FileChooser portal
  covers without the grant. Narrowing each app by hand (4.2) takes a decision
  per app. The rules decide for all of them, and you can undo it per app.

  In the app matrix the rules leave no measured app with `home` or the whole
  host ([confinement.md](../confinement.md)). The kept grants are rare. Of the
  roughly 4,200 apps in the Flathub database, about 20 have `host-os` and about
  10 the whole `xdg-config`, `xdg-data`, `~/.config` or `~/.local/share`. No
  measured app of the matrix has any of them.
- **Risk.** Narrowing only removes access. A read-only grant stays read-only,
  and a replacement that the entry already grants more widely is left as it is.
  Nothing the app controls can widen its sandbox through it. The cost is
  breakage.
  - **Apps that find files on their own lose them.** Photo and music libraries
    scan folders, and editors and IDEs open a folder by path. Recent-file lists
    and command-line arguments also name host paths. Apps that manage files in
    a fixed folder of the home directory lose it too. An AppImage manager that
    moves AppImages into its own folder and writes launchers to
    `~/.local/share/applications` loses both.
  - **Not every dialog uses the portal.** The signal shows that the app's
    toolkit can call the portal. Every GTK 3 app has the client code, but only
    `GtkFileChooserNative` uses the portal, so GTK 3 apps are the most likely
    to break. GTK 4's `GtkFileDialog` and `GtkFileChooserNative` use it too, a
    plain `GtkFileChooserDialog` does not. An app with its own file dialog
    shows only the files of its sandbox. The document portal can hand over
    folders, but only when the app asks for one.
  - **An app can avoid narrowing** by not having the portal's client code. It
    then keeps the grant it has without the option. A typelib in a directory
    the wrapper names, outside the wrapper's own package, can point the search
    at any library in the store. That can only make the app look as if it could
    use the portal, which narrows it.
  - **`user-dirs.dirs` can move the directories.** `xdg-documents` and
    `xdg-download` are the directories your `user-dirs.dirs` names, as under
    Flatpak. An app that keeps a writable `xdg-config` or `~/.config` can
    rewrite that file and point either directory at any other path from its
    next start. It gains nothing the original grant did not give, but narrowing
    then protects little. The report still marks the grant as narrowed, so
    check the `not narrowed` lines for a writable `xdg-config` or `~/.config`.
    A writable Flathub grant of `xdg-config/user-dirs.dirs` itself is dropped
    as a host-escape grant
    ([4.3](#43-host-escape-grants-are-not-taken-from-flathub)).
  - **`documentPortal = false`** keeps the files the user picks from reaching
    the app.
- **Default.** `"flathub"`: the grants are applied as Flatpak applies them, and
  the profiles, wrappers and report are as without the option.
- **Who is affected.** Only users who turn it on, and of their apps those with
  a broad grant that a rule covers and that show the signal. `broadGrantsCheck =
  "error"` treats a narrowed grant as resolved, so an app the rules narrow does
  not stop the build.
- **How to decide.** Turn it on if you want broad grants gone by default and
  prefer fixing an app that breaks over reviewing every app. The report marks
  each narrowed grant `NOTE: narrowed: <grant> -> <replacement>, FileChooser
  portal`, with the program and library that have the signal. It marks each
  broad grant the option keeps `NOTE: not narrowed: <grant> (<reason>)`. If an
  app needs more, add the folders it needs with `apps.<name>.permissions`, set
  `apps.<name>.strictness = "flathub"`, or list the grant in
  `apps.<name>.acknowledgedBroadGrants`.
- **Recommended.** Off for a system you do not watch, on for one where you read
  the report after updates. The app matrix can run with the rules
  (`scripts/app-matrix --strictness narrowed`, [app-matrix.md
  9](../app-matrix.md#9-local-use)). Compare its result with a run without them
  to see which apps they break.
- **Evidence.** [Narrowing by
  rule](../configuration.md#narrowing-by-rule-strictness--narrowed). The code
  is `lib/mkprofile/flatnix_mkprofile/narrowing.py`, `Plan.apply_narrowing` in
  `wrap.py` and `ExecScanner.file_chooser_portal` in `component.py`. The first
  also validates the table: it names every broad grant, only user directories
  are replacements, and only grants that cover them are replaced.
  - `lib/tests/test_mkprofile.py` `Narrowing`: each rule in each mode, the
    rules' signal, kept grants and their reasons, global and per-app values,
    `broadGrantsCheck` and the report's lines. User and acknowledged grants
    stay untouched, and a key the user grants or revokes gets no replacement. A
    replacement never lowers a grant. Compared with the default mode, access is
    only removed.
  - `FileChooserPortalDetection` in the same file: also the typelib path. It
    covers a wrapper that sets `GI_TYPELIB_PATH`, a typelib that names GTK by
    its store path, and invalid typelibs and names. It also covers the limits
    and the unchanged X11 policy search.
  - `lib-tests` `narrowing`: a real build of GNOME Text Editor, whose Flathub
    `host` grant becomes `xdg-documents` and `xdg-download` with GTK 4 as the
    evidence. A grant the configuration adds stays, and the default profile
    keeps `host`.
  - `eval-narrowing`: the default leaves every wrapper's spec unchanged, and
    the options reach it.
  - The app matrix's narrowed mode, run locally in its VM for the two Python
    GTK apps of the matrix (PDF Arranger and Gear Lever). Both start and show
    the same window as without the option. That does not show that every
    feature works. The matrix finds none of its canary files in their sandbox,
    and three without the option, through `host`. The figures are in
    [confinement.md](../confinement.md).

  CI does not run the narrowed mode, and no VM test opens a file through the
  portal under the option yet.

## 4.15 The permissions viewer prints Nix, it changes nothing

- **What.** `flatnix permissions <appId>` lists an app's effective permissions
  with the layer each one comes from. `--nix` prints the
  `apps.<name>.permissions` list that would change them: your current entries
  and, commented out, the finish-arg that revokes each other grant. The origin
  of each permission is recorded at build time in the profile
  (`match.layerGrants`), only with `security.flatnix.permissionOrigins = true`.
- **Why.** Flatseal can't list flatnix apps, and the grants it writes are
  ignored ([4.6](#46-flatpak-override-files-restrictions-only-fail-closed)).
  The keyfile that `flatnix info --show-permissions` prints says what an app
  may do, but not why. To narrow an app you had to compare the Flathub
  database, the curated overrides and your own configuration.
- **Risk.** The command writes no file and changes no permission, so it can't
  widen a sandbox. You make every change in the configuration and rebuild. The
  snippet offers only revoking lines and never suggests a grant.
  - Its output comes from the profile and the override files. Flatpak's own
    override files can only take grants away
    ([4.6](#46-flatpak-override-files-restrictions-only-fail-closed)). Grants
    come only from flatnix's runtimeOverrides directory, while runtimeOverrides
    is on. They are shown as rows marked `override file (at launch)`, with no
    revoking line. The report flags an app whose own permissions reach that
    directory ([4.7](#47-runtimeoverrides-experimental)).
  - Values are printed with control characters escaped. In the snippet they are
    Nix strings in which `${` is escaped, so a pasted line interpolates
    nothing.
  - The launcher never applies the record of the layers. If it is missing or
    can't be read, the sources are unknown.
  - A permission is attributed to the last layer that set it as it is. One that
    no layer set as it is (a build-time adjustment) is shown as such. A grant
    that your entry repeats from an earlier layer is shown as yours and gets no
    revoking line. Deleting it from the list does not take it away, so write
    the revoking finish-arg instead.
  - The record makes each profile larger by roughly the size of its permissions
    once per layer.
- **Default.** The command is installed with the other `flatnix` commands and
  runs only when called. `permissionOrigins` is off. The profiles are then
  unchanged, and the command shows the sources only of apps with a single
  layer.
- **Who is affected.** Users who run the command. With the option on, every
  wrapper is rebuilt once.
- **How to decide.** Turn `permissionOrigins` on when you narrow apps and want
  to see which grants are Flathub's, flatnix's or your own.
- **Recommended.** Off by default, on while you review your apps' permissions.
- **Evidence.** [Where a permission comes
  from](../configuration.md#where-a-permission-comes-from) and
  `launcher/src/permview.rs`.
  - Unit tests in `launcher/src/permview_tests.rs`: `snippet_applies` (every
    revoking line, applied after the profile, takes away exactly its grant) and
    `hostile_values_stay_inert`.
  - `launcher/tests/permissions_cli.rs`: the command against a fake store and
    throwaway home, with an override file.
  - The builder's record: `build_permissions` in
    `lib/mkprofile/flatnix_mkprofile/wrap.py`, tested by `PermissionOrigins` in
    `lib/tests/test_mkprofile.py`.
  - `eval-option-plumbing`: absent from every wrapper's spec by default.

## 4.16 Permission diffs in pull requests: a report, not a gate

- **What.** The optional GitHub Action `.github/actions/permissions-diff`
  builds the permissions manifest of a configuration at a pull request's base
  and head. It writes the `flatnix-permissions-diff` result to the job summary.
  With `fail-on-widen` it fails the job when an app is new, widened, or lost
  its sandbox while its package stays installed (updates.md 2.2). A `baseline`
  input compares with a reviewed manifest in the repository instead, read at
  the base commit. The optional `.github/actions/permissions-diff-comment`
  posts the report as a pull request comment from a separate `workflow_run` job
  ([updates.md
  2.4](../updates.md#24-in-pull-requests-to-your-configuration-github-action-optional)).
- **Why.** A configuration kept in a repository changes through pull requests,
  often a flake bump that nobody reads line by line. The activation notice
  (4.8) comes after the merge. The report shows the change before it.
- **Risk.**
  - **The author controls the job.** Building the manifest evaluates and builds
    the pull request's Nix code on the runner. On `pull_request` the pull
    request can also change the workflow file. Its author can make the report
    say anything, or nothing. The report helps with ordinary changes and
    dependency updates. It does not stop a hostile one.
  - **Never use `pull_request_target`.** The same code would get a write token
    and the repository's secrets. The documentation and the action's own
    description say so, but the action can't prevent it.
  - **The comment job has a write token.** It reads a report that the pull
    request's code wrote, so it treats it as untrusted data. It never checks
    out or runs the pull request's content. It validates the report's structure
    and size, and posts only on an open pull request whose head is the commit
    the first run tested. It puts every string from the report inside a code
    block, where Markdown, HTML and `@` mentions do nothing. The author can
    still choose what the comment says about their own pull request.
  - **The baseline needs branch protection.** With `baseline`, a pull request
    can't change what it is compared with, but anyone who can merge to the base
    branch can.
  - **A base that does not build fails the job**, so a broken base branch
    blocks every pull request until it is fixed.
  - **Long changes are cut.** A single change longer than about 4000 characters
    (a long environment variable) is cut in the report and marked. The app
    still counts as widened, and `flatnix-permissions-diff` run locally shows
    all of it.
- **Default.** Off. Nothing runs unless a repository adds the action.
  `fail-on-widen` is `false`, `upload-report` is `false`, and there is no
  comment.
- **Who is affected.** Only repositories that add the action, most of all those
  that accept pull requests from people they do not fully trust.
- **How to decide.** If you review your own flake bumps, the job summary is
  enough. Add the comment workflow if reviewers read pull requests and not job
  summaries. Use `fail-on-widen`, or a team baseline with `CODEOWNERS` on the
  baseline file, when a widened sandbox must not be merged without a second
  look. A green job does not prove that a pull request from someone else is
  harmless.
- **Recommended.** Run the action on `pull_request` with `contents: read` and
  `persist-credentials: false` on the checkout. Pin every action of the job to
  a commit. Use the manifest attribute (`system.build.flatnixPermissions`) as
  the configuration. Give the comment workflow only the permissions it lists.
- **Evidence.** [updates.md
  2.4](../updates.md#24-in-pull-requests-to-your-configuration-github-action-optional).
  - `scripts/tests/test_permissions_diff_action.py`: runs the action's script
    on a throwaway repository. It covers report validation, untrusted strings
    in code blocks and over-long tool output, which is cut and not fatal. The
    comment is refused for a closed pull request, another commit or a malformed
    report.
  - The workflow `.github/workflows/permissions-diff-action.yml` runs the
    action on a two-commit fixture repository (`tests/permissions-diff-action`)
    on GitHub's runner.
## 4.17 dconf defaults, locks and `migrate-path`

- **What.** With `dconf.enable = true` the launcher does what Flatpak's
  `flatpak_run_add_dconf_args` does at every launch of a GUI app. There is one
  switch for all apps, and a CLI sandbox never gets the files.

  **Defaults and locks.** The launcher reads the dconf profile of the user it
  runs for. From there it reads the user's own database in
  `~/.config/dconf/user` and the system databases the profile names. It writes
  two files, which bubblewrap binds read-only into the sandbox at
  `/etc/glib-2.0/settings/defaults` and `/etc/glib-2.0/settings/locks`. They
  hold the default values and the locks under the app's own settings path,
  which is its app ID with `.` as `/`. They also hold those under the `paths`
  of its `[X-DConf]` entry.

  dconf paths are case-sensitive, and as in Flatpak the `migrate-path` itself
  gives no defaults or locks. Say an app's settings are at
  `/org/gnome/calculator/` while its ID gives `/org/gnome/Calculator/`. It gets
  the administrator's defaults there only if its entry's `paths` names that
  path.

  **Migration.** The launcher can copy the user's own values under the entry's
  `migrate-path` once, into `config/glib-2.0/settings/keyfile` in
  `~/.var/app/<appId>`. It does so when that file does not exist yet and the
  `migrate-path` is the app's own path. That is Flatpak's check: equal but for
  case, `-` and `_`, and a version number at the end.

  GLib's keyfile settings backend, which GSettings uses in a sandbox without
  access to dconf, reads all three files.
- **Why.** Parity with Flatpak. Defaults and locks an administrator sets in a
  system dconf database then reach sandboxed apps too. An app whose Flathub
  entry has a `migrate-path` keeps the settings it had before it was sandboxed.
  About a hundred do, many of them GNOME apps. Without it these apps start with
  the defaults of their schemas.
- **Risk.**
  - **The launcher parses files that other programs write**, and it runs
    unsandboxed. Any program of the user can replace the user's database, also
    a sandboxed app with read-write access to `~/.config` (`home`,
    `xdg-config`). The dconf profile, which names the databases, can come from
    `DCONF_PROFILE` or from `$XDG_RUNTIME_DIR/dconf/profile`. An app granted
    `xdg-run/dconf` can write the latter, and it can name any file as a
    database (`file-db:`).

    The reader is new code (GVDB and GVariant, a port of GLib's and dconf's).
    It opens only regular files, skips files over 32 MiB and checks every
    offset against the file. It skips values that are not in GVariant's normal
    form, the only form dconf writes. It is fuzzed, also against GLib itself.
    It has a fixed work budget and limits of 100,000 keys and directories, 256
    directory levels below a path and 8 MiB of output. Past any of them it
    gives up with a warning. The app then starts without the files. It skips a
    value that holds more than about a million values inside it.
  - **These limits have gaps:**
    - The work budget counts operations, not time. It counts the items each
      lookup scans and the parents it follows. It also counts the bytes it
      hashes, compares, lists and parses, the values inside each value and the
      bytes of the paths the walk builds. A database can be built to make every lookup slow, with all items
      in one hash bucket or directories nested deep. It uses the budget up in
      well under a second. The walk checks the total of all databases once per
      key or directory, and a database whose own lookups pass the budget
      answers nothing more. One read that consults many databases is counted
      only after it ends, so a profile naming many such databases takes longer.
    - The output cap counts each value as it is printed. If many keys share one
      large value, the reader stops after a few of them. It does not limit a
      single string. One as large as the file is parsed and printed whole
      before the cap stops the walk. For a moment that takes memory many times
      the file's size.
    - A directory listing whose names pass 16 MiB reads as empty in that
      database. A lock table whose names pass 16 MiB stops the reader.
    - Reading the files is not counted. Every database the profile names is
      read whole into memory at each launch, up to 32 MiB each, and a profile
      can name any number. One that names a large file many times can exhaust
      memory and get the launcher killed, so the app does not start.
    - A lookup that runs out of budget at the very end of the walk reads as an
      unset key, not as an error.

    So a hostile database or profile can make the launcher skip the files with
    a warning, or give an app wrong defaults or locks. It can also delay the
    launch or use a lot of memory for a moment, up to stopping the launch. It
    can't widen the sandbox. A program that can write these files can already
    stall or mislead the host's own dconf clients.
  - **The app sees the system's defaults and locks of the paths its entry
    names.** These can be any path, so an administrator's settings for other
    programs are visible to it. The user's values only come from under the
    checked `migrate-path`. That check is only as narrow as the app ID, and an
    ID with few components gives a broad path. The ID comes from the reviewed
    Flathub metadata or from your own `apps.<name>.appId`, and must have at
    least three components. Flatpak also copies the user's value of each single
    key `paths` names, wherever it is. flatnix only does so for keys below the
    checked `migrate-path`, so an entry can't get the user's value of another
    program's key.
  - **The copied values can be private**, such as recent files or account
    names. They are the app's own settings, which it could read from dconf when
    it was not sandboxed. In an ephemeral run (4.12) the data directory is new
    each time, so the copy is made at every start.
  - **Locks don't contain a hostile app.** As in Flatpak, they are advice to
    GLib inside the sandbox. An app can ignore them, for example by writing its
    keyfile directly.
  - **The keyfile write can't be redirected.** It goes below the app's data
    directory and follows no symbolic link in any component. The file gets a
    temporary name first and is moved into place without replacing what is
    there. An app that plants a file or link at that name only stops its own
    migration.
- **Default.** Off. Flatpak does this for every app, so it may become the
  default later.
- **Who is affected.** Only users who turn it on, and of their apps only those
  that use GSettings without dconf access (the keyfile backend). An app with
  dconf access (`--talk-name=ca.desrt.dconf` and the dconf runtime directory)
  keeps using dconf itself and ignores the files.
- **How to decide.** Turn it on if an administrator manages settings through
  system dconf databases. Turn it on too if you start to sandbox your GNOME
  apps and want them to keep their settings. Leave it off if neither applies,
  or if you do not want the launcher to read the dconf databases at every
  launch.
- **Recommended.** Off unless one of the reasons above applies.
- **Evidence.** The code is `launcher/src/dconf.rs` (profile, sources, the
  engine's read, list and lock rules, `flatpak_dconf_path_is_similar`),
  `launcher/src/gvdb.rs` and `launcher/src/gvariant.rs`, each with unit tests.
  - `launcher/tests/dconf_fixture.rs`: a database `dconf compile` wrote, every
    value printed as dconf reads it (fixtures in
    `launcher/tests/fixtures/dconf`).
  - `dconf_keyfile_is_written_once_and_never_through_a_link`,
    `slow_databases_run_out_of_work_budget` and the dry run
    `dconf_defaults_and_locks_only_when_enabled`.
  - The fuzz targets `gvdb` and `gvariant_glib`
    ([`launcher/fuzz/README.md`](../../launcher/fuzz/README.md)).
  - `vm-dconf`: with the option off, no files and the schema's defaults. With
    it on, the sandbox has the system default and lock of the app ID's own path
    and none for the `migrate-path`. The user's value is copied once and not
    again, and the app's writes stay out of dconf.

## 4.18 Secret Service access: every unlocked password, as under Flatpak

- **What.** About 230 of the roughly 4,200 Flathub entries (about 5 %) grant
  `--talk-name=org.freedesktop.secrets`, the Secret Service API that GNOME
  Keyring, KeePassXC and KWallet serve. 2 of them own it (the password managers
  Enpass and KeePassXC). About 50 grant a KWallet name (`org.kde.kwalletd`,
  `kwalletd5`, `kwalletd6`), about 10 of them without the Secret Service. Of
  the 100 apps of the app matrix, 13 grant it, among them the Chromium-family
  browsers, Visual Studio Code, Obsidian, Signal and VLC.

  flatnix applies these grants as Flatpak does. The report marks every app that
  keeps one, from any layer, with `NOTE: Secret Service access (<name>=talk):
  can read every password stored in your unlocked keyrings, not only its own`.
  An app that owns the name gets `NOTE: provides the Secret Service`. The
  manifest records them as `secretService`, and `flatnix info
  --show-permissions` adds the same as a comment after the permissions.
- **Why.** The Secret Service does not know which client stored which secret. A
  client that may talk to it can list the items of every collection and read
  each secret in an unlocked one. Usually that is the login keyring, which
  unlocks when you log in. It holds what every other program stored there, such
  as browsers' cookie encryption keys, mail and chat accounts and Git
  credentials. Some desktops keep Wi-Fi and VPN secrets there. KWallet asks
  once per application before it opens a wallet, but the client sends the
  application name it asks about.

  Apps need the grant to keep their own logins. Without it, an app that uses it
  logs you out at every start or stores the password in plain text. The report
  uses a NOTE and not a CHECK, because Flatpak gives the same access. The
  service runs no code for its caller, so it is not a host-escape name (4.3).
- **Risk.** A compromised or hostile app with the grant can read, change or
  delete every secret in your unlocked keyrings while it runs. A locked
  collection asks you to unlock it, and the app can trigger that prompt. A
  sandbox can't limit this, only the service could. GNOME Keyring does not.
  KeePassXC can ask before it hands out each entry when its Secret Service
  integration is set to confirm access. The keyring's own sockets
  (`xdg-run/keyring`: the SSH agent and the control socket) are a separate
  grant, kept read-only (6.9).
- **Default.** The Flathub grant is kept, and the report says so.
- **Who is affected.** Everyone who has an app with the grant installed and
  keeps passwords in a keyring. On GNOME and KDE that is nearly everyone.
- **How to decide.** Keep it for apps that log in to something and that you
  trust with all your stored passwords (a browser, a mail client). Revoke it
  from apps that do not need to store a password (a media player, an editor
  without accounts). They then fall back to their own storage or ask again.
  Apps built on libsecret can also use the Secret portal, which gives each app
  a secret of its own. The host must run a portal backend that implements it.
  GNOME Keyring's does.
- **Recommended.** Revoke it per app where it is not needed:
  ```nix
  security.flatnix.apps.vlc.permissions = [
    "--no-talk-name=org.freedesktop.secrets"
    "--no-talk-name=org.kde.kwalletd6"
  ];
  ```
  Lock the keyring when you do not need it, and keep high-value secrets in a
  password manager that confirms each access.
- **Evidence.** The counts come from `db/flathub-permissions.json`
  (`sessionBus` entries) and `tests/apps/apps.json`.
  - `lib/tests/test_mkprofile.py` `SecretService`: the names a grant reaches,
    also through wildcards, the report's NOTE lines, and the launcher's list
    being equal to the report's. The Flathub grant is kept, recorded, revoked
    by `--no-talk-name` and added by the configuration.
  - `launcher/src/run/info.rs` `secret_service_grants_are_marked`.

## 4.19 One package per app ID

- **What.** One app ID belongs to one installed package in each list, as in a
  Flatpak installation. The lists are `environment.systemPackages`, one user's
  `users.users.<name>.packages` with that user's Home Manager `home.packages`,
  and a standalone Home Manager's `home.packages`. The system's list and a
  user's list may each hold one package of an app ID.

  Two packages whose sandboxes get one app ID in the same list are an error:
  - The evaluation fails when `apps.<name>.appId` (or a `wrapPackage` `appId`)
    gives them the ID.
  - The build of the app index fails when flatnix found the ID itself. It comes
    from a Flathub match, the alias table or the package's own desktop or
    metainfo ID.

  The message names the packages and an `apps.<name>.appId` line for each but
  one. That is the one whose package name is the ID's last component, else the
  first. Launcher entries that start an installed app under its identity (5.3),
  packages left unsandboxed and CLI sandboxes do not count.

  Two different builds (store paths) of one package name (`lib.getName`)
  already fail the evaluation if the name is probably an app's: a Flathub app's
  last ID component, an alias or an `apps.<name>` entry. The usual cause is an
  enabled `programs.<name>` option, which installs a build of its own, such as
  `programs.firefox` with its policies. The message names each build's store
  path, that option and the build it installs. Other names are left to the app
  index, whose lines then show the store paths too.
- **Why.** The app ID is the sandbox's identity. It names `~/.var/app/<appId>`,
  `$XDG_RUNTIME_DIR/app/<appId>`, the portal permission store's entries,
  `/.flatpak-info`, the desktop file alias and the profile that `flatpak run`,
  `flatnix info` and the app index look up. Two packages under one ID share all
  of that, and a lookup by app ID finds only one of them.
- **Risk.** Before 0.4, flatnix accepted such a pair. Both shared every
  permission granted through a portal and used one data directory, for example
  two versions of one browser on one browser profile. A lookup by app ID
  (`flatnix-run --show-permissions <appId>`) could describe the other package's
  sandbox, because `system-path` on NixOS ignores collisions and keeps one of
  the two `share/flatnix/<appId>.profile.json`. `flatpak run <appId>` refused
  the ID as ambiguous. Home Manager's `home-path` failed with a message that
  did not say why.

  The check changes no sandbox. Its costs are:
  - A configuration that built before can fail now.
  - The check by package name can stop two builds of one name although one has
    a desktop file with another ID. The build would have told them apart.
    Install one under a package name of its own.
  - If you keep both packages, the second one starts with an empty
    `~/.var/app/<new ID>`. For an ID that Flathub does not know it gets the
    strict profile, so grant what it needs with `apps.<name>.permissions`.

  An unsandboxed app never fails the check. `apps.<appId>.enable = false` skips
  it for a name whose ID the alias table knows, and for every name whose ID it
  does not know. A Flathub app installed both system-wide and in a user's list
  still shares its data directory. Flatpak's system and per-user installations
  of one app do the same.
- **Default.** An error since 0.4. The 0.3.x branch only warns, from its
  release after 0.3.1 on: at evaluation for IDs the configuration sets, and on
  activation for IDs found at build time. 0.3.1 and earlier said nothing
  outside the app index's build log.
- **Who is affected.** Configurations with two builds of one app in one list:
  - one app listed twice, because an option such as `programs.firefox.enable`
    installs its own build and the package is in `environment.systemPackages`
    too
  - two versions, or a `-bin` and a source build
  - packages that the alias table maps to one Flathub app, such as several
    frontends of one emulator
  - nixpkgs' `firefox` and `firefox-esr`, which both have the package name
    `firefox` and match `org.mozilla.firefox`. Home Manager can't install these
    two together anyway, because they collide on `lib/firefox` without flatnix
    too.
- **How to decide.** If you don't need both builds, keep one. If you do, decide
  which one keeps the app ID with its data and Flathub permissions. Give the
  other its own ID with the line the message prints. If both have one package
  name, first install one of them under another `pname` ([Two packages with one
  app ID](../troubleshooting.md#two-packages-with-one-app-id)).
- **Recommended.** One package per app. For a second build:
  ```nix
  security.flatnix.apps.example-editor-nightly = {
    appId = "org.example.Editor.nightly";
    permissions = [ "--share=network" ];
  };
  ```
- **Evidence.** The build check and its message are in `modules/app-index.py`.
  The evaluation check is `explicitAppIdClashes` in `modules/findings.nix`, and
  `sameNameClashes` and `programsFor` for two builds of one name. Their
  messages are in `modules/diagnostics.nix`. `modules/nixos.nix` and
  `modules/home-manager.nix` have the assertions, and `environment.extraSetup`
  and `home.extraProfileCommands`, which make the profiles depend on the index.
  - `eval-app-id-programs`: these fail with both store paths and the option:
    NixOS `programs.firefox` with `pkgs.firefox`, and Home Manager
    `programs.chromium` with `commandLineArgs` and `pkgs.chromium`, standalone
    and in a user's list inside NixOS. The option alone, `programs.thunderbird`
    with `pkgs.thunderbird` and an app unsandboxed by its app ID do not fail.
  - `eval-app-id-clashes`: explicit IDs fail in NixOS, a user's list and Home
    Manager, with the line that separates them. Distinct IDs,
    `apps.<appId>.enable = false`, a package left unsandboxed, a launcher-only
    package, a renamed package and a system and a user package do not fail. The
    profiles depend on the index.
  - `app-id-clashes`: two packages that resolve to one ID at build time fail
    the index of the system, of a user and of Home Manager. With the printed
    line they build. It also covers the suggested IDs, packages named only by
    their store path, quoted attribute names and one package name twice. A
    launcher profile and one profile reached twice are covered too.
  - nixpkgs' `firefox` with `firefox-esr` was checked by hand and not in CI,
    because the wrappers need both browsers' closures.

  The report's `CHECK: one app ID for several packages` spans all lists, so it
  can name a system and a user package that are allowed.

## 4.20 Configuration written outside the sandbox is not read

- **What.** A sandboxed app reads its configuration from `~/.var/app/<appId>`.
  Its `$XDG_CONFIG_HOME` and `$XDG_DATA_HOME` point there, and so do the
  persistent directories of its Flathub entry (`.mozilla`, `.thunderbird`). Its
  `/etc` is the sandbox's own. So these files have no effect on it:
  - files that Home Manager's `programs.*`, `xdg.configFile`, `xdg.dataFile`
    and `home.file` write
  - NixOS `environment.etc` files, such as the policies of
    `programs.chromium.extraOpts` and `programs.firefox.policies`

  flatnix does not copy or link them into the sandbox. It warns at evaluation
  time (`warnIgnoredConfig`, on by default). The warning names each file below
  `~/.config/<name>`, `~/.local/share/<name>`, `~/.<name>` or `/etc/<name>`
  whose `<name>` is a name of a wrapped app that looks graphical. It leaves out
  a file that a grant brings to where the app reads it.
- **Why.** The sandbox separates an app's data from the host's as Flatpak does,
  and the same paths hold the configuration. Showing the host's configuration
  directories to every app would show it every other program's settings too.
  You can grant a single file read-only, which keeps the separation. The
  warning matches by name (the package name, `meta.mainProgram`, the last
  component of an app ID known at evaluation time and, for files of the home,
  the Flathub entry's persistent directories). It uses no list of programs and their paths.
- **Risk.** The app runs with its defaults while you may believe your settings
  apply. For managed browser policies this is weaker than you intended. A
  hardening policy, an extension block list or a forced setting in
  `/etc/chromium/policies` or `/etc/firefox/policies` does not reach the
  sandboxed browser.

  The warning can miss a file in a directory named otherwise, and it can name a
  file the app does not read anyway. Thunderbird's `~/.thunderbird` is only
  found through its Flathub entry. The warning leaves out two kinds of file:
  - placeholders (`.keep`, `.gitkeep`)
  - native-messaging host manifests, in a `native-messaging-hosts` or
    `NativeMessagingHosts` directory, such as the browser connectors GNOME and
    Plasma write to `/etc/chromium`. A manifest names a host program for the
    browser to start. Inside the sandbox it would run in the browser's sandbox,
    and a desktop's host program does not work there. See the FAQ, "Do browser
    extensions that talk to native programs work". A manifest you wrote
    yourself for a program that would work there is not named either.
- **Default.** Not shown to the app. One evaluation warning lists the files,
  each once.
- **Who is affected.** Fully declarative setups: Home Manager users with
  `programs.mpv`, `programs.zathura`, `programs.qutebrowser`,
  `programs.firefox.profiles`, `programs.thunderbird.profiles` and the like,
  and NixOS hosts with browser policies.
- **How to decide.** For a file the app only reads (settings, policies), grant
  it. For files the app writes itself (a browser profile), let the app keep its
  own copy in `~/.var/app/<appId>`. If you need Home Manager to manage them,
  leave the app unsandboxed (`apps.<name>.enable = false`).
- **Recommended.** Grant each file read-only where the app reads it.
  - For a file in the home, use `apps.<name>.permissions = [
    "--filesystem=xdg-config/<path>:ro" ];` (or `xdg-data/<path>`). Grant the
    file itself and not its directory. Home Manager's links lead into the
    store, and the sandbox does not show the store paths behind the links of a
    granted directory. The file is shown only once its directory exists in
    `~/.var/app/<appId>/config`. The app usually creates it on its first start,
    and until then the launcher skips the grant with a warning.
  - For `/etc`, use a read-only `extraBinds` of the directory, which is
    re-created with the store files behind it (architecture.md §6.11). The path
    the app reads inside can differ. Firefox reads `/app/etc/firefox`
    ([FAQ](../faq.md#does-it-work-with-programsfirefox)).

  `warnIgnoredConfig = false` turns the warning off.
  [Troubleshooting](../troubleshooting.md#a-sandboxed-app-ignores-my-configuration)
  has examples.
- **Open decision.** flatnix could link the configured files into
  `~/.var/app/<appId>` itself, with an opt-in such as
  `apps.<name>.mirrorConfig`. That would write into a directory the app can
  change, and decide for each app which files it may read. It is not built.
- **Evidence.**
  - `eval-ignored-config` (tests/eval/ignored-config.nix) names
    `xdg.configFile` and `programs.mpv` into `~/.config/mpv`,
    `programs.firefox` profiles, and `programs.chromium.extraOpts` into
    `/etc/chromium`. Each file is named once, also for an app listed twice
    (`programs.thunderbird` with `pkgs.thunderbird`). Home Manager's Firefox
    `.keep` placeholders and a native-messaging manifest in `/etc/chromium` are
    left out.
  - In the same check, a grant of the file or an `extraBinds` of
    `/etc/chromium` silences the warning, and a grant of the directory does
    not. A command-line tool's configuration, an unsandboxed app and
    `warnIgnoredConfig = false` give none.
  - `vm-home-manager-standalone` has two Home Manager files in a test app's
    configuration directory. The one granted with `xdg-config/<path>:ro` is
    readable in the app's `$XDG_CONFIG_HOME` once its directory exists there.
    Before, the launch warns and skips it. The other is not there.

  No test covers that Chromium applies a policy bound from `/etc/chromium`.

## 4.21 Home Manager `apps` entries replace NixOS ones

- **What.** Inside NixOS, the Home Manager module's `apps` is the NixOS `apps`
  with the Home Manager entries on top (`//`). An entry of the same key
  replaces the whole NixOS entry. Evaluation warns for each such key and names
  each setting that is lost:
  - list items (`permissions`, `extraBinds`, `envPassthrough`, ...) and
    attributes (`environment`, `limits`) the Home Manager entry lacks
  - other settings that differ from the default when the Home Manager entry
    neither repeats nor sets them
- **Why.** Replacing keeps one rule for every field, and a user's apps get what
  the user writes. A deep merge would need a rule per field. For example, it
  would have to decide whether a later grant undoes an earlier revocation. The
  user also could not drop a NixOS setting at all.
- **Risk.** Sandboxes can get wider. An administrator's narrowing, such as
  `apps.firefox.permissions = [ "--nofilesystem=home" ]` or `network =
  "no-lan"`, is lost for a user who adds anything under the same key, for
  example `apps.firefox.extraBinds`. The administrator can't prevent it. A user
  who controls their Home Manager configuration can set any `apps` entry
  anyway, so Home Manager is no security boundary against its own user.
- **Default.** Replaced, with the warning.
- **Who is affected.** NixOS hosts that set `apps.<key>` and have Home Manager
  users who set the same key.
- **How to decide.** If the NixOS settings should apply to the user too, repeat
  them in the Home Manager entry (`apps.<key>.permissions =
  osConfig.security.flatnix.apps.<key>.permissions ++ [ ... ];`). If the user
  should get other values, set them there.

  A scalar set in the Home Manager entry counts as the user's choice and is not
  reported. A list item or attribute is reported until the entry repeats it.
  Inside `mkIf`, `mkMerge`, `mkForce` (any `mkOverride`) and `mkOrder` the
  check looks at what the entry sets. A scalar under a true `mkIf` counts as
  set, one under a false `mkIf` does not. Only an entry given in another form
  (a function) counts as setting every scalar.
- **Recommended.** Repeat the NixOS settings in the Home Manager entry, as
  above.
- **Evidence.**
  - `eval-home-manager-shadowed-apps` (tests/eval/ignored-config.nix): an entry
    that only adds `extraBinds` is reported with the dropped `permissions`,
    `appId` and `environment` item. One that repeats them, an explicit `appId`
    of the user's own and a key NixOS does not have are not. An entry inside
    `mkIf`, `mkForce` or `mkMerge` is reported with the dropped `network` and
    `appId`, unless it sets them.
  - `eval-home-manager-inherit`: the entry replaces.
