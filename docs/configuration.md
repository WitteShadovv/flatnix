# Configuring flatnix

This page is for changing what flatnix does: what one app may reach,
which packages are sandboxed, and the global defaults. It starts with
common tasks, then lists every option.

All options live under `security.flatnix`, with the same names in the NixOS
module and the Home Manager module. `nix build .#options-doc` renders the
full reference with every option's description.

## Common tasks

In `apps.<name>`, `<name>` is the package name (`lib.getName`), such as
`firefox` or `gimp` ([Per-app overrides](#per-app-overrides)). After a
change, rebuild and check the app's lines in the report
([Reading the report](troubleshooting.md#reading-the-report)).

**Give an app access to a folder.** Grant it in Flatpak's syntax; `:ro`
makes it read-only:

```nix
security.flatnix.apps.gimp.permissions = [ "--filesystem=~/Pictures/scans:ro" ];
```

A writable grant into your home directory lets the app change files that
unsandboxed programs use, so the report marks it; read
[Sharing data with unsandboxed programs](#sharing-data-with-unsandboxed-programs)
before you add one.

**Take away something Flathub grants.** Use the negated option with the
name the report gives:

```nix
security.flatnix.apps.someapp.permissions = [
  "--nofilesystem=home"            # revoke Flathub's home grant,
  "--filesystem=xdg-documents"     # add back the folder the app needs,
  "--unshare=network"              # and take away the network
];
```

[Narrowing broad grants](#narrowing-broad-grants) explains which grant
names to revoke.

**Give an unknown app its Flathub permissions.** An app that flatnix does
not match to Flathub gets the strict profile (no network, no bus names, no
host files) under the default `defaultPolicy = "strict"`. If it is on
Flathub, name its ID:

```nix
security.flatnix.apps.myapp.appId = "org.example.MyApp";
```

**Confirm an app's ID.** An app that flatnix matched to Flathub but whose
ID it could not confirm runs without Flathub's broad grants, and the
report says `CHECK: app ID <id> not confirmed`. If the package is that
app, set the line the report gives
([Confirming an app ID](#confirming-an-app-id)).

**Leave one app unsandboxed.** `apps.<name>.enable = false`, or list it in
`exclude`.

**Give an app X11 back** on a Wayland session:
`apps.<name>.x11 = "flatpak"` ([Apps that need X11](apps.md#apps-that-need-x11)).

**Let an app start sub-sandboxes or relaunch itself:**
`apps.<name>.spawn = "sandbox"` or `"all"` ([The Spawn portal](#the-spawn-portal)).

**Copy an app's old settings into its sandbox:** `flatnix-migrate`
([Moving existing app data](#moving-existing-app-data)).

## Options

### General

| Option | Default | Meaning |
|---|---|---|
| `enable` | `false` | Wrap GUI apps. |
| `defaultPolicy` | `"strict"` | Apps without a Flathub match: `strict` gives them the strict profile, `unsandboxed` leaves them unwrapped. |
| `apps.<name>` | `{ }` | Per-app overrides, see [Per-app overrides](#per-app-overrides). |
| `exclude` | `[ ]` | Never wrap these (package names or packages). |
| `useBuiltinExcludes` | `true` | Apply the curated list `lib/data/excludes.json`. |
| `extraPackagesToWrap` | `[ ]` | Wrap and install these, ignoring the heuristics, the built-in excludes, `passthru.flatnixSkip` and the shape of a wrapper made elsewhere (but not `exclude`). |
| `desktopComponents` | `"sandboxed"` | Detected desktop components (bars, launchers, notification daemons): `sandboxed` sandboxes them and lists them in the report; `unsandboxed` leaves them all unwrapped. To run one you trust unsandboxed, list it in `exclude`. `report-only` is the deprecated name of `sandboxed`. See [security-tradeoffs.md 5.1](security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals). |
| `userLaunchers` | `[ ]` | Launcher packages your configuration wrote, trusted like the configuration. Home Manager's `xdg.desktopEntries` are recognised without this. |
| `warnBroadGrants` | `false` | One informational warning that lists the apps that keep a broad Flathub filesystem grant, such as `home`, `host` or the whole `xdg-config`. |
| `warnIgnoredConfig` | `true` | Warn about configuration files that Home Manager (`programs.*`, `xdg.configFile`) or NixOS (`environment.etc`) writes for a sandboxed app where the app does not read them. See [A sandboxed app ignores my configuration](troubleshooting.md#a-sandboxed-app-ignores-my-configuration). |
| `broadGrantsCheck` | `"off"` | `"error"` fails the build of every app that keeps a broad Flathub filesystem grant you have not acknowledged. See [Narrowing broad grants](#narrowing-broad-grants). |
| `cves.enable` | `false` | Install `flatnix cves`, which lists known vulnerabilities in each app's package closure next to its broad grants (vulnix, on request only). `cves.package` picks vulnix. See [cves.md](cves.md). |
| `strictness` | `"flathub"` | `"narrowed"` replaces broad Flathub filesystem grants by narrow ones, by the rules in `lib/data/narrowing.json`. See [Narrowing by rule](#narrowing-by-rule-strictness--narrowed). |
| `permissionOrigins` | `false` | Record in each profile what every permission layer set, so that `flatnix permissions <appId>` shows where each permission comes from. Changes no permission. See [Where a permission comes from](#where-a-permission-comes-from). |
| `databaseMaxAgeDays` | `90` | Warn when the Flathub database is this many days older than the nixpkgs you build with (evaluation never reads the clock; `flatnix doctor` checks the same limit against the current date). `null` turns it off. See [Updates](updates.md). |
| `permissionChanges.onActivation` | `true` | Print the sandboxes a new generation widens, narrows, adds or removes when it is activated. |
| `permissionChanges.baseline` | `null` | A reviewed copy of `/etc/flatnix/permissions.json`. Evaluation warns when an app's Flathub permissions differ from it. |
| `permissionChanges.baselineCheck` | `"warn"` | `warn`, or `error` (a failed assertion) for a difference from the baseline. |
| `fhs.enable` | `true` | Sandbox `buildFHSEnv` packages in FHS mode. `false` passes them through unsandboxed. |
| `fhs.x11` | `"policy"` | X11 for FHS-mode apps that declare Wayland and X11: `policy` (the `x11` policy decides, as for every app) or `declared` (under `wayland-preferred` they keep the X11 they declare). See [trade-off 2.4](security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11). |
| `imperativeRun.enable` | `false` | Enable `flatnix run <installable>`: build a flake's package with this configuration's settings and run it sandboxed. See [Running a package imperatively](#running-a-package-imperatively). |

### Sandbox

| Option | Default | Meaning |
|---|---|---|
| `hardening.readOnlyRoot` | `true` | `--remount-ro /`, with `$HOME` as a tmpfs. |
| `hardening.ioUring` | `"allow"` | io_uring: `allow` (as Flatpak) or `deny` (a second seccomp filter makes `io_uring_setup`, `io_uring_enter` and `io_uring_register` return `ENOSYS`). See [trade-off 1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring). |
| `wayland.securityContext` | `"auto"` | Wayland security-context-v1: `auto` (the context when the compositor offers it, else the raw socket), `require` (apps with Wayland access refuse to start without it, also in X11 sessions) or `off`. One setting for every app; only `require` guarantees the context for apps with `allowUserNamespaces`, which warn on the raw socket under `auto`. See [trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket). |
| `x11` | `"wayland-preferred"` | The X11 policy: `flatpak`, `wayland-preferred` or `deny` (below). |
| `landlock` | `"auto"` | Landlock scoping of abstract Unix sockets and signals: `auto`, `require` or `off`. |
| `systemdScope` | `true` | One transient systemd scope per app instance. |
| `documentPortal` | `true` | The document portal mount and file forwarding. |
| `a11yBus` | `true` | Proxy the accessibility bus. |
| `hostClosureFallback` | `"nix-store"` | What the launcher does with a host store path that is missing from `host.json`: `nix-store` runs `nix-store -qR` once and caches the result, `none` binds the path alone. |
| `runtimeOverrides` | `false` | Experimental: read `flatpak override`-style files from `/etc/flatnix/overrides` and `~/.local/share/flatnix/overrides` at launch. |
| `notifyBlocked` | `false` | A desktop notification when the session bus proxy refuses an app a D-Bus name, with the Nix line that would grant it. Per app: `apps.<name>.notifyBlocked`. See [Notifications for refused D-Bus names](#notifications-for-refused-d-bus-names). |
| `dconf.enable` | `false` | The host's dconf defaults and locks for each app's own settings path (and the `paths` of its `[X-DConf]` entry) at `/etc/glib-2.0/settings`, and on an app's first start a copy of the user's values under its `migrate-path`, as Flatpak does. See [trade-off 4.17](security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path). |

The values of `x11`:

- `flatpak`: X11 as the app's permissions declare it.
- `wayland-preferred`: no X11 for apps that declare Wayland while Wayland
  is available, unless the build shows them to be X11-only clients or
  forced to X11 by a toolkit backend setting. This
  breaks other apps that need X11; see
  [Apps that need X11](apps.md#apps-that-need-x11). For apps that share
  the network it holds only where Landlock works (Linux 6.12 or later);
  without Landlock the launcher warns and starts the app anyway.
- `deny`: no X11 for any app. Apps that share the network need Landlock.

### Portals and Spawn

| Option | Default | Meaning |
|---|---|---|
| `spawn.enable` | `true` | Spawn for flatnix apps, through flatnix's own `flatnix-flatpak-portal.service`. |
| `spawn.defaultAccess` | `"none"` | Spawn access of apps without `apps.<name>.spawn`: `none`, `sandbox` or `all`. |
| `spawn.interceptFlatpakPortal` | `false` | Opt-in: the system Flatpak's `flatpak-portal.service` starts `flatnix-spawn` instead. |
| `spawn.maxInstances` | `256` | Live sub-instances per app instance. |
| `spawn.realFlatpak` | from `services.flatpak` | Where `flatnix-spawn` passes Spawn calls of real Flatpak apps (only with `interceptFlatpakPortal`). |
| `spawn.flatpakPortalPackage` | `pkgs.flatpak` | Provides the portal binary for flatnix's own portal unit. |
| `flatpakShim.enable` | `null` | The `flatpak` shim for `flatpak run` lines that portals write. `null`: on, unless `services.flatpak.enable` is set. |

[The Spawn portal](#the-spawn-portal) explains the Spawn options. The shim
and the DynamicLauncher portal are described in
[Background apps, autostart and launchers](desktop-integration.md#background-apps-autostart-and-launchers).

With `services.flatpak.enable`, Spawn is off with a warning unless you
choose otherwise ([Next to a real Flatpak](#next-to-a-real-flatpak)).

`spawn.interceptFlatpakPortal` needs `services.flatpak.enable`; without it,
the option is ignored with a warning. Standalone Home Manager needs
`spawn.realFlatpak` instead. Real Flatpak apps' Spawn calls are passed to
the real `flatpak` unchanged.

`flatpakShim.enable = true` turns the shim on next to Flatpak too, and
`false` turns it off without a warning. Standalone Home Manager with the
default `null` installs the shim, but a host `flatpak` takes every call.

### Chromium and Electron

| Option | Default | Meaning |
|---|---|---|
| `chromiumSandbox.browsers` | `null` | Chromium-family browsers: `zypak`, `disabled` or `unsandboxed-app`. `null` is `zypak` when Spawn is available (`spawn.available`), else `unsandboxed-app`. |
| `chromiumSandbox.electron` | `null` | Electron apps, same values. `null` is `zypak` when Spawn is available, else `disabled`. |
| `zypakPackage` | `flatnix.packages.<system>.zypak` | zypak, for apps in zypak mode. |

[Chromium and Electron apps](apps.md#chromium-and-electron-apps) explains
the three modes.

### Theming

| Option | Default | Meaning |
|---|---|---|
| `hostTheming` | `true` | Show the host's GTK themes, `~/.themes`, `~/.icons`, toolkit configuration and selected Qt theme plugins to apps, read-only. Per app: `apps.<name>.hostTheming`. |

See [Theming](desktop-integration.md#theming).

### CLI sandboxes

| Option | Default | Meaning |
|---|---|---|
| `cli.<name>` | `{ }` | Opt-in sandboxes for command-line tools, see [Using CLI sandboxes](cli-sandbox.md#using-cli-sandboxes). |
| `cliShell.default` | `null` | The `cli` entry that `flatnix-shell` uses without `-s`. |

### NixOS only

| Option | Default | Meaning |
|---|---|---|
| `wrapServicePackages` | `true` | Also wrap `services.dbus.packages`. |
| `wrapSystemdPackages` | `true` | Also wrap `systemd.packages`. |
| `warnHostX11Exposure` | `true` | Warn when sshd forwards X11 (`services.openssh.settings.X11Forwarding`) or `services.xserver.displayManager.xserverArgs` leave TCP on (`-listen tcp`): sandboxed apps with the network can reach X11 over TCP ([Security trade-offs 2.2](security-tradeoffs/02-display.md#22-x11-over-tcp)). |
| `homeManager.enable` | `true` | Add the Home Manager module to `home-manager.sharedModules`. |
| `extraHostClosureRoots` | `[ ]` | Extra roots for `/etc/flatnix/host.json`. |
| `audio.playbackOnlyServer.enable` | `true` when an `apps.<name>.audio` is `"playback-only"` | Run the playback-only PulseAudio server for every user ([Audio: playback only](#audio-playback-only)). Set it for apps that only Home Manager sets to `"playback-only"`. |

### Packages and read-only options

| Option | Default | Meaning |
|---|---|---|
| `package`, `database`, `seccompFilters` | from this flake | The launcher, the Flathub database and the seccomp filters. |
| `wrapPackage` | read-only | The configured wrap function, for packages set elsewhere. |
| `flatpakShim.active` | read-only | Whether the shim serves flatnix apps. |
| `spawn.available`, `spawn.status`, `spawn.yielded` | read-only | Whether Spawn is wired (`false` when flatnix gave way to Flatpak), why, as the report prints it, and whether it is off because flatnix gave way to Flatpak (`flatnix doctor` warns then). `apps.<name>.spawn`, such as Steam's `"all"`, works only when `spawn.available` is `true`. |

## Per-app overrides

The keys of `security.flatnix.apps` are either a package name
(`lib.getName`, matched at evaluation time) or an app ID (it contains a dot,
and is matched at build time). When both match an app, the package-name
entry is applied last.

Prefer package-name keys. App IDs are only known when a wrapper is built, so
every app-ID key, even one that matches nothing, is passed to every wrapper.
Adding or changing one rebuilds all wrappers: on a desktop about 200 small
derivations, against about 15 for a package-name key. An unknown
package-name key gets a "did you mean" warning; app-ID keys are not
checked.

```nix
security.flatnix.apps = {
  # Flatpak override syntax, applied after the Flathub permissions
  firefox.permissions = [ "--filesystem=xdg-download" "--nosocket=x11" ];

  # keyed by app ID
  "org.gnome.TextEditor".permissions = [ "--nofilesystem=host" "--filesystem=xdg-documents" ];

  # start from nothing instead of the Flathub entry
  someapp = {
    replacePermissions = true;
    permissions = [ "--socket=wayland" "--device=dri" ];
  };

  # an app Flathub does not know under its nixpkgs name
  myapp.appId = "org.example.MyApp";

  # environment, extra binds, host variables passed through
  otherapp = {
    environment = { FOO = "1"; BAR = null; };   # null = unset
    extraBinds = [ { src = "/run/media"; mode = "ro"; } ];
    envPassthrough = [ "MY_TOKENLESS_SETTING" ];
  };

  # may start sub-sandboxes (flatpak-spawn --sandbox, Spawn with SANDBOX)
  someotherapp.spawn = "sandbox";
  # may also relaunch itself through Spawn (Steam: pressure-vessel)
  steam.spawn = "all";

  # Chromium's own sandbox: zypak, disabled or unsandboxed-app
  brave.chromiumSandbox = "disabled";

  # Flatpak's behaviour: none of the host's themes or toolkit configuration
  someotherapp.hostTheming = false;

  # raw X11 next to Wayland for one app (an x11 grant in `permissions`
  # is rewritten by the X11 policy too), or no X11 at all for another
  x11app.x11 = "flatpak";
  anotherapp.x11 = "deny";

  # an app that needs abstract Unix sockets of the host or of its own
  # other instances (Flatpak's behaviour)
  legacyapp.landlock = "off";

  # may add launchers to the menu through the DynamicLauncher portal
  # (web apps, shortcuts); off by default
  webbrowser.dynamicLauncher = true;

  # a browser that builds its own namespace sandbox (more kernel attack
  # surface; see docs/apps.md, Firefox-based browsers)
  librewolf.allowUserNamespaces = true;

  # do not wrap this one at all
  gimp.enable = false;
};
```

The per-app options:

| Option | Default | Meaning |
|---|---|---|
| `enable` | `true` | `false` leaves the app unwrapped. |
| `appId` | `null` | Force the app ID (only for package-name keys). A Flathub ID set here is confirmed: the app gets the entry's broad grants too ([Confirming an app ID](#confirming-an-app-id)). |
| `permissions` | `[ ]` | Flatpak finish-args, applied in order on top of the Flathub or strict permissions ([Permission syntax](#permission-syntax)). |
| `replacePermissions` | `false` | Start from an empty context instead of the Flathub entry or the strict profile. |
| `extraBinds` | `[ ]` | Extra bind mounts, not written to `/.flatpak-info` ([Extra binds](#extra-binds)). Prefer `--filesystem=` permissions, which portals understand. |
| `environment` | `{ }` | Variables set in the sandbox; `null` unsets one. |
| `envPassthrough` | `[ ]` | Host variables copied in, in addition to the built-in allowlist. |
| `spawn` | `null` | Spawn access: `none`, `sandbox` or `all` ([The Spawn portal](#the-spawn-portal)). `null` uses `spawn.defaultAccess`. |
| `chromiumSandbox` | `null` | `zypak`, `disabled` or `unsandboxed-app`. `null` uses the global setting for the app's kind. |
| `hostTheming` | `null` | Override `hostTheming` for this app. |
| `x11` | `null` | The X11 policy for this app. `null` uses the global value. |
| `landlock` | `null` | Landlock IPC scoping for this app. `null` uses the global value. |
| `ioUring` | `null` | io_uring for this app and its Spawn sub-sandboxes: `allow` or `deny`. `null` uses `hardening.ioUring`. |
| `dynamicLauncher` | `false` | Let the app reach the DynamicLauncher portal ([The DynamicLauncher portal is opt-in](desktop-integration.md#the-dynamiclauncher-portal-is-opt-in)). |
| `allowUserNamespaces` | `false` | Let the app create user namespaces and `chroot` ([Firefox-based browsers](apps.md#firefox-based-browsers)). |
| `acknowledgedBroadGrants` | `[ ]` | Broad Flathub filesystem grants you accept under `broadGrantsCheck = "error"`, such as `[ "home" ]` ([Narrowing broad grants](#narrowing-broad-grants)). `strictness = "narrowed"` never narrows them. |
| `strictness` | `null` | This app's `strictness`: `"narrowed"` or `"flathub"`; `null` uses the global option ([Narrowing by rule](#narrowing-by-rule-strictness--narrowed)). |
| `ephemeral` | `false` | Every instance starts with a fresh, empty `~/.var/app/<appId>` that is deleted at exit ([Ephemeral runs](#ephemeral-runs)). |
| `limits` | `{ }` | Memory, CPU, I/O and task limits of the app's systemd scope ([Resource limits](#resource-limits)). |
| `network` | `null` | `"no-loopback"` or `"no-lan"`: a private network namespace through pasta, without the host's loopback (and LAN) ([Network control](#network-control)). `null` or `"host"`: the host's namespace. |
| `audio` | `null` | `"playback-only"`: the app plays sound through a separate, restricted PulseAudio server, but cannot record, see microphones or control other streams, and gets no `/dev/snd` (NixOS with PipeWire; [Audio: playback only](#audio-playback-only)). `null` or `"full"`: the profile's sound access, as in Flatpak. |

In Home Manager inside NixOS, these entries are merged over the NixOS
`security.flatnix.apps`; a Home Manager entry replaces a NixOS entry of the
same key as a whole. Evaluation names the NixOS settings that are lost that
way; repeat them in the Home Manager entry to keep them
([trade-off 4.21](security-tradeoffs/04-identity-permissions-and-data.md#421-home-manager-apps-entries-replace-nixos-ones)).

To see what an app finally gets, after the Flathub entry, your Nix options
and all override files, see
[Inspecting the effective permissions](troubleshooting.md#inspecting-the-effective-permissions).

### Permission syntax

`permissions` accepts the context options of `flatpak override`, each as
one string `--<option>=<value>`:

- `--share`, `--socket`, `--device`, `--allow`, their negations
  (`--unshare`, `--nosocket`, `--nodevice`, `--disallow`) and their `-if`
  forms (`--share-if`, `--socket-if`, `--device-if`, `--allow-if`).
- `--filesystem`, `--nofilesystem` and `--persist`.
- `--env` and `--unset-env`.
- `--own-name`, `--talk-name` and `--no-talk-name`, plus the `--system-*`
  and `--a11y-own-name` forms.
- `--add-policy` and `--remove-policy`.
- `--usb`, `--nousb` and `--usb-list`, in Flatpak's list syntax:
  `;`-separated queries, `!` for a hidden one, one or more lines.
- `--no-desktop`, which Flatpak ignores, and flatnix ignores too.

`--env-fd` and `--usb-list-file` are refused. An fd number means nothing in
a Nix option, so use `--env`. Instead of a list file, write
`"--usb-list=${builtins.readFile ./usb-devices}"`.

flatnix rejects the following when the configuration is evaluated or
built:

- any other option;
- an unknown filesystem mode suffix such as `:rwx` or `:RO` (only `:ro`,
  `:rw` and `:create` are valid);
- an unknown condition in `--share-if`, `--socket-if`, `--device-if` or
  `--allow-if` (Flatpak accepts it, and the grant then never applies);
- a path that would expose flatnix's or Flatpak's bookkeeping;
- names that `/.flatpak-info` cannot hold as written, which Flatpak accepts
  and then leaves out of that file: an `--env` or `--unset-env` name that
  is empty or has a control character, `[`, a leading `#` or a space at
  either end, and an `--add-policy` or `--remove-policy` key whose
  subsystem or key is not a valid key-file name.

### `flatpak override` and Flatseal files

Restrictions you made with `flatpak override` or Flatseal for the same app
ID, or globally, also apply to the flatnix app at launch. Grants in those
files do not: each launch names them in one warning, and
`flatnix info <appId> --show-permissions` lists them after the permissions.
Make the grants you want in `apps.<name>.permissions`; a grant you did not
make may come from an app that can write the file.

If such a file is broken (GLib cannot parse it, or it holds an invalid
value), the launch stops with exit status 125 and names the file and line,
as `flatpak run` does: starting without the file could drop a restriction
such as `!network`. flatnix also stops when the file exists but cannot be
read, where Flatpak would ignore it. Fix the file, or remove it with
`flatpak override --reset <appId>` (add `--user` for your own overrides).
[architecture.md §6.11](architecture.md#611-hardening-beyond-flatpak-all-)
describes the trade-off.

### Extra binds

`extraBinds` refuses destinations and sources that would break the
sandbox, such as `/`, `/proc`, `/run/flatpak`, the bus, Wayland, `at-spi`
and `doc` sockets in the runtime directory, `/run/systemd`, `/nix/var` and
`~/.var`. It refuses the sources `/`, `/run` and `/run/user` at any
destination: they hold the runtime directory's `.flatpak` and `.dbus-proxy`
directories, which a bind does not mask. Use `--filesystem=host`, which
masks them, or bind the directories the app needs.

### Confirming an app ID

flatnix takes an app's Flathub identity, and with it the app's Flathub
permissions, from what the package says about itself. It counts four
signals, each once: the package ships the app's desktop or metainfo ID
(`id`), one of its programs is named like the app's command (`program`),
its Nix package name is the app's (`pname`, also through the curated alias
table), and its `meta.homepage` is the one Flathub lists (`homepage`). Two
signals match the app. Three *confirm* it, as does an `apps.<name>.appId`
you set. A match that is not confirmed keeps Flathub's permissions without
the broad ones: `home`, `host`, `host-os`, `host-root`, `host-etc`, the
whole `xdg-config`, `xdg-data`, `~/.config`, `~/.local` and
`~/.local/share`, in any mode, and `--device=all`, which becomes
`--device=dri`. The report then says, for example:

```text
CHECK: app ID org.example.Editor not confirmed (desktop-id match; signals: id, homepage; 3
  needed): broad grants withheld: --filesystem=home; if this package is org.example.Editor,
  confirm it with security.flatnix.apps.example-editor.appId = "org.example.Editor";
  (docs/security-tradeoffs.md 4.11)
```

Check that the package is the app (its source, its homepage), then set
that line. All signals come from the package, so a package written to pose
as an app can still collect three; confirming is your statement that it
is the app. `acknowledgedBroadGrants` does not confirm an ID. If you do
not want the broad grants anyway, leave the ID unconfirmed and add the
directories the app needs with `apps.<name>.permissions`. See
[security-tradeoffs.md 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it).

### One package per app ID

As in a Flatpak installation, one app ID belongs to one installed package.
The app ID names the app's data directory (`~/.var/app/<appId>`), its
portal permissions, its desktop file and its sandbox profile. Two packages
with one ID in `environment.systemPackages`, in one user's packages
(`users.users.<name>.packages` and that user's Home Manager
`home.packages`), or in a standalone Home Manager's `home.packages` make
the evaluation fail (an ID set with `apps.<name>.appId`) or the build fail
(an ID flatnix found itself), with a message that names both packages and
the line to add. The system's list and a user's list may each hold the
app, as Flatpak allows a system and a per-user installation. Launcher
entries that start an installed app under its identity, packages left
unsandboxed and CLI sandboxes do not count. One app installed twice, such
as `programs.firefox.enable = true` with `pkgs.firefox` in the list too,
fails the evaluation, with the option that installs one of the builds:
remove the package from the list
([Two packages with one app ID](troubleshooting.md#two-packages-with-one-app-id)).

Give a second build its own ID:

```nix
security.flatnix.apps.example-editor-nightly = {
  appId = "org.example.Editor.nightly";
  # not a Flathub ID: the strict profile, plus what the app needs
  permissions = [ "--share=network" "--filesystem=xdg-documents" ];
};
```

It then keeps its data in `~/.var/app/org.example.Editor.nightly`. When
both packages have one package name (`lib.getName`), such as nixpkgs'
`firefox` and `firefox-esr`, `apps.<name>` cannot tell them apart; install
one under a name of its own, `(pkgs.firefox-esr // { pname = "firefox-esr"; })`,
and use that name. See
[Two packages with one app ID](troubleshooting.md#two-packages-with-one-app-id)
and [security-tradeoffs.md 4.19](security-tradeoffs/04-identity-permissions-and-data.md#419-one-package-per-app-id).

### Narrowing broad grants

About a quarter of Flathub's apps have a broad filesystem grant: `home`,
`host`, `host-os`, `host-root`, or the whole `xdg-config`, `xdg-data` or
`~/.local`. flatnix applies them as Flatpak does when the app's ID is
confirmed ([Confirming an app ID](#confirming-an-app-id)). Each of them, when
writable, equals running code outside the sandbox: `home`, `host` and
`host-root` let the app change your shell start-up files and the scripts
on your `PATH`, and the whole `xdg-config`, `xdg-data` or `~/.local` lets
it add autostart entries, systemd user units, `.desktop` files and
programs in `~/.local/bin`
([Sharing data with unsandboxed programs](#sharing-data-with-unsandboxed-programs)).
The report lists them under `broadGrants` and marks each app with one of
these lines:

- `CHECK: not meaningfully sandboxed: <grants> reach ...` for `host` and
  `host-root`, read-only ones too
  ([security-tradeoffs.md 6.2](security-tradeoffs/06-host-exposure.md#62-filesystemshost-and-host-root));
- `NOTE: write access to your home (<grants>) ...` for a writable `home`,
  `xdg-config`, `xdg-data`, `~/.config`, `~/.local` or `~/.local/share`;
- `NOTE: broad Flathub filesystem grant: <grants>` for the others.

To narrow an app, revoke each grant that its line lists, by name, then add
back the directories the app needs:

```nix
# the line says: home
security.flatnix.apps.someapp.permissions = [
  "--nofilesystem=home"
  "--filesystem=xdg-documents"
];
```

Each grant is revoked on its own: `--nofilesystem=host` removes a `host`
grant and leaves a separate `home` grant in place. Use the name the line
gives: `xdg-config` and `~/.config` name the same directory but are
separate grants, as in Flatpak, so `--nofilesystem=~/.config` leaves an
`xdg-config` grant in place. `--nofilesystem=host:reset`
revokes every filesystem grant of the Flathub entry, the narrow ones
too, so add back everything the app needs and check the report afterwards.

To make every broad grant a decision of yours, set
`security.flatnix.broadGrantsCheck = "error"`. The builder then fails for
each app that keeps a broad grant of its Flathub entry which no
`apps.<name>.acknowledgedBroadGrants` lists. It runs after the builder has
found the app ID, so it also covers apps whose ID comes from their
metainfo or desktop file. The error names the package, the app ID and the
grant, and gives both ways out:

```nix
# narrow it
security.flatnix.apps.someapp.permissions = [ "--nofilesystem=home" ];
# or accept it
security.flatnix.apps.someapp.acknowledgedBroadGrants = [ "home" ];
```

`"home"` accepts the grant in any mode. `"home:ro"` accepts only the
read-only grant, so an update that makes it writable fails the build
again. An acknowledgement names the grant as the report's line does:
`"~/.config"` does not accept an `xdg-config` grant. A grant you add with
`permissions` is not checked, and an app that is not wrapped never fails.
Without the option, an update of the database that adds a broad grant to
an app you use passes without notice; with it, the build stops.

The error lists every unacknowledged grant of one app. A package with
several apps stops at the first of them, so fix that one and rebuild to
see the next. `system.build.flatnixReport` (Home Manager:
`home.flatnixReport`) shows each failing package as `error` with the same
message and keeps the package's apps with their `NOTE` and `CHECK` lines,
so one report build lists every failing package. See
[security-tradeoffs.md 4.2](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants).

#### Narrowing by rule: `strictness = "narrowed"`

Instead of narrowing each app by hand, you can let flatnix narrow the broad
grants of every app, or of chosen apps, by a fixed set of rules. It is off
by default.

```nix
security.flatnix.strictness = "narrowed";                  # every app
security.flatnix.apps.gimp.strictness = "narrowed";        # one app
security.flatnix.apps.someapp.strictness = "flathub";      # keep one app as Flathub has it
```

The rules are in `lib/data/narrowing.json` and are keyed by grant, never by
app:

| Flathub grant | Under `"narrowed"` |
|---|---|
| `home`, `host`, `host-root` | `xdg-documents` and `xdg-download`, in the grant's own mode (a read-only grant stays read-only); every other file through the file chooser and the document portal |
| `host-os`, the whole `xdg-config`, `xdg-data`, `~/.config`, `~/.local`, `~/.local/share` | kept: no rule yet |

A rule applies only when the app can use the FileChooser portal: one of its
programs, or a library or plugin it loads, carries the portal's client code
(GTK 3 and 4, Qt's portal platform theme, Chromium, Electron). A Python or
JavaScript GTK app counts too: the search follows the GObject
introspection typelibs its wrapper puts on `GI_TYPELIB_PATH` to GTK. Without
that signal the app keeps its grant. A grant you add with `permissions`, or list
in `acknowledgedBroadGrants`, is never narrowed, and `broadGrantsCheck`
treats a narrowed grant as resolved. When your `permissions` set the
grant's key themselves, granting it again or revoking it
(`--nofilesystem=home`), the rule leaves it to them and adds no
directories. The rules do little for an app that also keeps a writable
`xdg-config` or `~/.config`: it can point `xdg-documents` and
`xdg-download` elsewhere through `user-dirs.dirs`.

The report marks each narrowed grant, and each broad grant that stays and
why:

```text
NOTE: narrowed: host -> xdg-documents xdg-download, FileChooser portal (strictness = narrowed; evidence: ...)
NOTE: not narrowed: xdg-config (no rule in lib/data/narrowing.json)
```

An app that opens files by path on its own loses the files it could reach
before: a photo or music library that scans folders, an editor that opens
a folder by path, a recent-files list. Give such an app the folders it
needs with `permissions`, or set its `strictness = "flathub"`. The app
matrix can run with the rules
([app-matrix.md 9](app-matrix.md#9-local-use)). See
[security-tradeoffs.md 4.14](security-tradeoffs/04-identity-permissions-and-data.md#414-narrowed-broad-grants-strictness--narrowed).

### Where a permission comes from

`flatnix permissions <appId>` lists an app's permissions as finish-args,
one per line, each with where it comes from. Like `flatnix info` and
`flatnix cves`, it also takes the package or program name of an installed
app (`flatnix permissions gnome-text-editor`), and suggests the closest
app ID for a name it does not know:

```console
$ flatnix permissions org.gnome.TextEditor
org.gnome.TextEditor (gnome-text-editor-51.0)
layers: flathub:org.gnome.TextEditor, module:apps.gnome-text-editor, policy:x11=wayland-preferred

  --share=ipc                               Flathub
  --socket=fallback-x11                     flatnix X11 policy (wayland-preferred)
  --socket=wayland                          Flathub
  --device=dri                              Flathub
  --filesystem=xdg-run/gvfsd                Flathub
  --nofilesystem=host                       your config (apps.gnome-text-editor)
  --filesystem=xdg-run/gvfs                 Flathub
  --filesystem=xdg-documents                your config (apps.gnome-text-editor)
  --talk-name=org.freedesktop.FileManager1  Flathub
  --talk-name=org.gtk.vfs.*                 Flathub
```

The sources are the app's Flathub entry, flatnix's strict base (apps
without a Flathub entry), the curated overrides in
`lib/data/nix-overrides.json` (`flatnix overrides`), layers flatnix
generates (the X11 policy, the Electron and Chromium settings, the FHS
mode, [narrowing by rule](#narrowing-by-rule-strictness--narrowed)), your `apps.<name>` entries, and an override file read at launch
([`flatpak override` and Flatseal files](#flatpak-override-and-flatseal-files)).
A permission that several layers set is shown with the last one, which is
the one that decides it. So a grant that your entry repeats from an
earlier layer is shown as yours, and `--nix` offers no line to revoke it:
deleting it from your list leaves the earlier layer's grant in place. To
take such a grant away, write its revoking finish-arg (`--nofilesystem=home`
for `--filesystem=home`) instead of deleting it. The list is what a launch applies: grants that
an override file takes away are listed below it.

`--nix` prints the list to paste into your configuration:

```console
$ flatnix permissions org.gnome.TextEditor --nix
# flatnix permissions org.gnome.TextEditor --nix
# Paste into your configuration and rebuild. A line that is commented out
# revokes a grant the app has now: uncomment the ones you do not want.
security.flatnix.apps.gnome-text-editor.permissions = [
  "--nofilesystem=host"
  "--filesystem=xdg-documents"
  # from Flathub
  # "--unshare=ipc"
  # "--nosocket=wayland"
  ...
  # from flatnix X11 policy (wayland-preferred)
  # "--nosocket=x11"
  ...
];
```

Your current entries come first, then, commented out, the line that
revokes each other grant. Uncomment the lines you want, add the
directories the app needs, replace the option in your configuration and
rebuild. The command only prints: it changes no file and no permission.
Grants that no finish-arg takes back (`--persist`, `extraBinds`, a
restriction) have no line.

Where each permission comes from is recorded at build time, and only
with

```nix
security.flatnix.permissionOrigins = true;
```

The record is part of each app's profile; the launcher never reads it.
Turning the option on or off rebuilds every wrapper. Without it,
`flatnix permissions` still lists the permissions and their revoking
lines; an app with a single layer (its Flathub entry, or the strict base,
and nothing else) is still shown with that source, the others with `?`,
and `--nix` cannot show your current entries, so keep them when you paste.
Without the record, `--nix` names the option by the package name; if your
entries for the app sit under another key (its app ID), merge the lines
into that entry instead of adding a second one.
See
[security-tradeoffs.md 4.15](security-tradeoffs/04-identity-permissions-and-data.md#415-the-permissions-viewer-prints-nix-it-changes-nothing).

### Ephemeral runs

An ephemeral run starts the app with a fresh, empty data directory and
throws it away when the app exits. It suits trying an app out, opening
something once without leaving history or caches behind, or starting from
a clean configuration without touching your real one.

The launcher, `flatnix-run`, is not on `PATH`; take it from the app's
wrapper first
([Debugging commands](troubleshooting.md#debugging-commands) shows how):

```sh
alias flatnix-run="$(awk '$1 == "exec" {print $2}' "$(command -v gnome-text-editor)")"
flatnix-run --ephemeral org.gnome.TextEditor            # one run
flatnix-run --ephemeral org.gnome.TextEditor notes.txt  # with arguments
```

```nix
# every launch of the app, also from its desktop entry
security.flatnix.apps.gnome-text-editor.ephemeral = true;
```

What happens:

- The app sees `~/.var/app/<appId>` (its `data`, `config` and `cache`
  directories, `$XDG_DATA_HOME` and the others, and its `--persist` paths)
  as usual, but the directory behind it is new for each instance. It lives
  in the instance's private directory under `$XDG_RUNTIME_DIR/.flatpak/`.
  The real `~/.var/app/<appId>` is neither shown nor created, and the data
  of an app that Flathub renamed is not migrated.
- The runtime directory must be a tmpfs (it is on any system with
  systemd-logind), so what the app writes stays in memory. The launcher
  refuses to start an ephemeral run when it is not.
- When the instance exits, the launcher deletes the directory. If the
  launcher is killed before it can, the next flatnix or Flatpak launch
  removes it with the rest of the dead instance's directory, and logging
  out clears the runtime directory in any case.
- An ephemeral launch is refused while a normal instance of the same app
  runs, and a normal launch while an ephemeral one runs. Instances of one
  app share `$XDG_RUNTIME_DIR/app/<appId>`, the app's `/tmp` and its D-Bus
  names, and most desktop apps hand a second launch over to the instance
  that already runs: the "ephemeral" window would then be the persistent
  instance, or the other way round. Several ephemeral instances may run at
  once; each has its own directory. Two launches started at the same
  moment are not checked against each other. The check runs in
  `flatnix-run`, so it covers only launches that go through it: when an
  ephemeral instance owns the app's D-Bus name, a desktop entry started
  by D-Bus activation or another program's `Activate`/`Open` call on that
  name reaches the running ephemeral instance directly, and what the
  window then writes is not kept.
- A Spawn relaunch of the app (rare; Steam uses it) is a new instance.
  With `apps.<name>.ephemeral` it gets its own empty directory; after
  `flatnix-run --ephemeral` it is refused, since it would use the real
  data.

What stays: an ephemeral run is not a sandbox of its own. Files the app
opens through the file chooser or the document portal are your real
files, and so are the paths of its filesystem grants (`home`,
`xdg-download` and the others): changes to them are kept. So are
permissions that portals store for the app ID (screenshots, background
running, notifications), secrets it saves through the Secret portal or a
keyring, and anything it sends over the network. See
[security-tradeoffs.md 4.12](security-tradeoffs/04-identity-permissions-and-data.md#412-ephemeral-runs-keep-portal-documents-and-grants).

Host theming (`hostTheming`) works as in a normal run: the host's
toolkit configuration is mounted read-only over the ephemeral `config`
directory. Nothing of the real `~/.var/app/<appId>` is looked at for it.

The build report has a `NOTE: ephemeral` line under each app with
`apps.<name>.ephemeral`, and `flatnix info <appId> --show-permissions` ends
with a `# Ephemeral:` comment for it. A one-off `flatnix-run --ephemeral` is not
part of the app's profile and shows in neither.

The data counts against the runtime directory's size limit (by default
about a tenth of the RAM) and against the app's memory: a large cache can
fill the runtime directory for the whole session. `limits.memoryMax`
([Resource limits](#resource-limits)) bounds it too, since memory in a
tmpfs is charged to the app that wrote it.

### Notifications for refused D-Bus names

An app that the sandbox refuses a D-Bus name often fails quietly: a tray
icon that does not appear, a feature that does nothing. With
`notifyBlocked`, flatnix tells you when that happens:

```nix
# every app
security.flatnix.notifyBlocked = true;
# or one app (null, the default, follows the global setting)
security.flatnix.apps.gnome-text-editor.notifyBlocked = true;
```

The session bus proxy then logs what it filters into a pipe that the
launcher reads while the app runs. The launcher sends a desktop
notification (`org.freedesktop.Notifications` on your session bus) for
two kinds of refusal it can attribute to one grant:

- the app asked to own a name it may not own (`RequestName`): the
  notification shows `"--own-name=<name>"`;
- the app called a name it may not even see: the notification shows
  `"--talk-name=<name>"`.

The notification shows the whole line to add, for example:

```nix
security.flatnix.apps."org.example.App".permissions = [ "--own-name=org.kde.StatusNotifierItem-2-2" ];
```

It never adds the line for you, and it offers no button that would: you
decide, in your configuration, and the next build applies it. The line
uses the app ID as the key, which always matches; a key by app ID rebuilds
every wrapper, so you may prefer to put the same permission under the
package name ([Per-app overrides](#per-app-overrides)).

What it does not do:

- A refused call to a name the app can see (the portal call rules, the
  narrowed grants of names on a desktop shell's connection) has no single
  grant that allows it and gets no notification.
- Names that run code or inject input on the host (the desktop shells,
  `org.freedesktop.systemd1`, `org.freedesktop.Flatpak`;
  [security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub))
  and the portal names that `dynamicLauncher` and `spawn` withhold get a
  notification that explains why no line is offered. So does a request to
  own a portal's name, whatever those settings are: owning it would let
  the app stand in for the portal.
- CLI sandboxes (`cli.<name>`) never notify, even with the global option
  on. Neither does an app with `--socket=session-bus`: its bus is not
  filtered, so nothing is refused.
- Each name is notified once per launch, at most five notifications per
  launch and at most one every five seconds; further refusals of that
  launch are dropped. Each launch starts afresh.
- Only the session bus is watched. While `FLATNIX_LOG_DBUS` is set, the
  proxy's log goes to the terminal as before and no notification is sent.
  The same holds while `FLATNIX_AUDIT=1` is set: audit mode reads the log
  and reports at exit instead
  ([Audit mode](troubleshooting.md#audit-mode)).
- Other blocks (files the sandbox does not show, Spawn calls refused by
  `spawn = "none"`, launches refused by policy) are not reported yet.

The app chooses which names it asks for, so a notification can suggest a
grant the app wants rather than one it needs. Read the name before you
add it. Three cases need care:

- An `--own-name` line for a name that a service of your desktop holds
  (`org.freedesktop.Notifications` or `org.freedesktop.secrets`, for
  example) lets the app take that name over when the service restarts,
  and answer other apps in its place. Only portal names are screened for
  this; add an own grant only for a name that belongs to the app.
- A refusal of a call that needed only to see a name (asking who owns it,
  for example) gets a `--talk-name` line, which grants more than that call
  needed: flatnix permissions have no grant that only shows a name.
- When the pipe drops log lines, a refusal can be put down to the name of
  the message before it. The line then names the wrong name, or a grant
  the app already has; check that the app does not already have it. See [security-tradeoffs.md, section 9](security-tradeoffs/09-smaller-trade-offs.md#9-smaller-trade-offs).

### Resource limits

`limits` caps what one app may use, through the transient systemd scope
that flatnix already starts each instance in
(`app-flatnix-<appId>-<instance>.scope`):

```nix
security.flatnix.apps.chromium.limits = {
  memoryMax = "4G";  # MemoryMax=: bytes, or a number with K, M, G or T
  cpuQuota = 200;    # CPUQuota=: percent of one CPU (200 = two CPUs)
  ioWeight = 50;     # IOWeight=: 1 to 10000, systemd's default is 100
  tasksMax = 1024;   # TasksMax=: processes and threads
};
```

There are no limits by default; each field you leave out keeps systemd's
default. When the app reaches `memoryMax`, the kernel reclaims its memory
and then kills processes of the scope. At `tasksMax`, creating another
process or thread fails. `cpuQuota` throttles the scope to that share of
CPU time. `ioWeight` is relative to other cgroups and takes effect only
where the user's systemd manager has the `io` controller delegated to
it and the disk's scheduler supports weights. systemd's default
`user@.service` delegates only `cpu`, `memory` and `pids`, so on most
systems `IOWeight` shows in `systemctl --user show` but does nothing;
delegating `io` takes a drop-in for `user@.service` with
`Delegate=cpu cpuset io memory pids`.

The scope holds the app, the launcher and its D-Bus proxy. Each Spawn
sub-sandbox (a browser's renderer processes under zypak, for example) gets
a scope of its own with the same limits, so the limits apply to each scope
separately, not to their sum. Services that the app starts through D-Bus
or a portal run outside the scope.

Limits need `systemdScope = true` (the default) and a systemd user
session. An app with limits gets its scope also when it is started from a
systemd service (D-Bus activation), where flatnix otherwise skips it, and
it does not start when the scope cannot be created, rather than run
without its limits. Limits are resource control, not a security boundary:
an app that can talk to the systemd user manager could change them. flatnix
does not take such a grant (`org.freedesktop.systemd1` on the session bus)
from Flathub, and the sandbox does not see systemd's private socket.

The build report has a `NOTE: resource limits` line under each app with
limits, and `flatnix info <appId> --show-permissions` ends with a
`# Resource limits:` comment that lists them. To check a running instance:

```sh
systemctl --user list-units 'app-flatnix-*'
systemctl --user show 'app-flatnix-<appId>-<instance>.scope' \
  -p MemoryMax -p CPUQuotaPerSecUSec -p IOWeight -p TasksMax
```

### Network control

An app with the network shares the host's network namespace, as under
Flatpak: it can reach every service on the host's loopback (`127.0.0.1`,
`::1`), every device on your LAN, and the host's abstract Unix sockets
([security-tradeoffs.md 6.6](security-tradeoffs/06-host-exposure.md#66-apps-with-the-network-reach-services-on-the-hosts-loopback)).
`network` gives such an app its own network namespace instead, connected
to the outside by [pasta](https://passt.top/) (passt), a user-mode
network stack from nixpkgs:

```nix
security.flatnix.apps = {
  # the internet and the LAN, but nothing on the host's loopback
  somechatclient.network = "no-loopback";
  # the internet only: no private, link-local or multicast addresses
  someproprietaryapp.network = "no-lan";
};
```

| Value | The app reaches | It does not reach |
|---|---|---|
| `null`, `"host"` (default) | everything the host reaches, as under Flatpak | |
| `"no-loopback"` | the internet, the LAN, DNS through the host's resolver | services on the host's loopback, the host's abstract Unix sockets, the host's own addresses |
| `"no-lan"` | the internet, DNS through the host's resolver | the above, and `10/8`, `172.16/12`, `192.168/16`, `100.64/10`, `169.254/16`, `fc00::/7`, `fe80::/10`, `fec0::/10`, multicast, and every network the host's interfaces are on at launch (the global IPv6 `/64` of your home network, a public IPv4 subnet) |

How it works:

- bubblewrap creates the namespace (`--unshare-net`) and waits. The
  launcher starts pasta for it with the host's loopback unmapped and
  without port forwarding in either direction, adds a packet filter and
  routing rules, and only then lets the app start. If any step fails, or
  the launcher
  dies on the way, the sandbox is killed before the app starts; the
  launcher says why.
- pasta copies the host's address and routes into the namespace, so the
  app sees the same address as the host. Connections leave through
  ordinary sockets of the host, so the host's outbound firewall and VPN
  apply as for any other program. The host's inbound firewall does not:
  a connection to one of the host's own addresses would arrive over the
  host's loopback. Both modes therefore refuse every
  address the host's interfaces have when the app starts. Addresses the
  host gets later are not covered until the app restarts
  ([6.5](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta)).
- The sandbox's `/etc/resolv.conf` names two link-local addresses that
  pasta forwards to the host's first resolver (port 53 only), also when
  that resolver listens on the host's loopback (systemd-resolved, a local
  dnsmasq). The host's `search`, `domain` and `options` lines are kept,
  so short names resolve as on the host.
- `no-lan` refuses the ranges above. The host's own networks come
  from the kernel's address list at launch: with IPv6, devices at home
  usually have public addresses in the router's `/64`, which no fixed
  range names. Prefixes shorter than `/8` (IPv4) or `/32` (IPv6) are left
  out. A network the host joins after the launch (a VPN that connects
  later) is not covered until the app restarts. Port 53 on the two
  resolver addresses stays open, in both modes; their other ports are
  refused.
- Both modes refuse an address twice in the namespace. Routing rules
  usually give an ordinary socket `EACCES` (`Permission denied`) at once.
  They do not stop an IPv4 socket that names its interface, nor all
  multicast and broadcast, so an nf_tables
  packet filter drops the same destinations for every socket: a UDP send
  then fails with `EPERM`, a TCP connect times out. The app has no
  capability in the namespace and cannot remove either.
- The kernel needs policy routing and nf_tables, which common
  distribution kernels have. Without nf_tables (also when its module may
  not be loaded, as with `security.lockKernelModules` when nothing loads
  it at boot: add `boot.kernelModules = [ "nf_tables" ]`) an app with
  either mode does not start. With IPv6 but no IPv6 policy routing, the
  app gets IPv4 only.
- Host services the app may use (D-Bus names such as GVfs or Avahi,
  printing, systemd-resolved) still reach the LAN on its behalf: the
  option covers only the app's own sockets.
- No port the app listens on is reachable from the host or the LAN.
- pasta runs as your user, one process per instance (in the app's
  systemd scope with `systemdScope` on), and exits within about a second
  after the sandbox.

The option applies only when the app has the network. An app without it
already has a namespace of its own with only a loopback; if a runtime
override later grants the network, the option applies then. Spawn
sub-sandboxes of the app get no network, and a relaunch through Spawn
gets its own private namespace. CLI sandboxes have the same modes as
`cli.<name>.networkMode` ([cli-sandbox.md §5.7](cli-sandbox.md#57-network)).

What stops working:

- discovery on the LAN (mDNS, SSDP, network printers, casting), under
  both modes: `no-lan` refuses multicast, and under `no-loopback` it
  leaves, but the answers do not come back through pasta;
- logins that redirect your browser to `http://127.0.0.1:<port>` of the
  app: the browser outside cannot reach that port;
- X11 or PulseAudio servers on TCP, and anything else the app is meant to
  reach on the host's loopback (a local proxy, a local model server);
- under `no-lan`, everything on the LAN: a NAS, a local media or sync
  server, a router's web interface.

Not part of this version: allowlists of host names, per-port rules, and
routing one app through a VPN or Tor. To send one app's traffic through
a proxy, set its proxy variables with `environment` (for example
`ALL_PROXY = "socks5h://proxy.example:1080"`) to a proxy that is not on
the host's loopback, or keep the app on the host's namespace for a proxy
there.

The trade-offs are in
[security-tradeoffs.md 6.5](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta).
To see what a launch would run: `flatnix-run --profile <profile>
--print-bwrap-args=json -- true` lists pasta's arguments under `network`.

### Audio: playback only

An app whose profile has the PulseAudio socket (`sockets=pulseaudio`,
which most media players, browsers and games get from their Flathub
entry) can play sound, but also record from every microphone and from
what other apps play, and control other apps' streams, as under Flatpak
([security-tradeoffs.md 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)).
`audio = "playback-only"` lets such an app play, and nothing more:

```nix
security.flatnix.apps = {
  # plays music, never needs the microphone
  somemusicplayer.audio = "playback-only";
  somegame.audio = "playback-only";
};
```

On NixOS this turns on `security.flatnix.audio.playbackOnlyServer`: a
second `pipewire-pulse` for every user, started on first use, with its
socket at `$XDG_RUNTIME_DIR/flatnix-pulse-playback/native`. The app gets
that socket at the usual place (`/run/flatpak/pulse/native`) in place of
the session's. The server plays into your session's PipeWire graph, so
the sound comes out of the same devices and shows up in your volume
control like any other stream. Every client of this server is
restricted, whatever it says about itself:

| The app can | The app cannot |
|---|---|
| play on any output device, through the PulseAudio protocol | record from any source: microphones, and the monitors of outputs (what other apps play) |
| list the output devices (with their monitors) and other apps' playback streams with their properties | see microphones or capture streams; they are not listed |
| | change the volume or mute of a device or the default output, or mute, move or end another app's stream |
| | load modules, or claim to be a sound manager (`media.category=Manager`) |
| | open the sound cards directly: it gets no `/dev/snd`, also not with `devices=all` |

Grants of PipeWire's own socket (`xdg-run/pipewire-0`) that come from the
app's Flathub entry are withheld, and listed with their reason by
`flatnix permissions <appId>`. A grant that would reach the session's sound
server another way, such as `--filesystem=host`, `xdg-run` itself or
`xdg-run/pulse`, is a build error that names it: remove it, or keep the
full socket for this app.

What it needs and what changes:

- PipeWire with WirePlumber (`services.pipewire.enable`,
  `services.pipewire.wireplumber.enable`); a build error says so
  otherwise. The original PulseAudio server is not supported.
- The NixOS module runs the server. In Home Manager inside NixOS, set
  `security.flatnix.audio.playbackOnlyServer.enable = true` in the NixOS
  configuration when only Home Manager sets `audio`; without it Home
  Manager warns, and the app starts without sound. Standalone Home Manager
  cannot run the server.
- Without the server's socket (the server is off, or failed) the app gets
  no sound server at all, never the session's socket, and the launcher
  warns.
- Apps that record (calls, recorders, voice chat, browsers used for
  meetings) lose the microphone: keep them on the full socket.
- Apps that use ALSA directly, without the PulseAudio plugin, have no
  sound, since `/dev/snd` is withheld.
- All apps with `"playback-only"` share the one server: they see each
  other's playback streams, as they see every other app's, but cannot
  change them.

Spawn sub-sandboxes of the app get the same treatment. CLI sandboxes do
not have this option. `null` or `"full"` (the default) keep the profile's
sound access as under Flatpak. The design, the threats it covers and what
it leaves open are in
[security-tradeoffs.md 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)
and [roadmap-v2.md §6.18](roadmap-v2.md#618-audio-isolation).

## Packages installed through other options

flatnix wraps the declarative package lists: `environment.systemPackages`,
`users.users.<name>.packages`, Home Manager's `home.packages`, and on NixOS
`services.dbus.packages` and `systemd.packages`. Packages set through other
options, such as `services.<x>.package`, are not seen by the hook and run
unsandboxed. Many `programs.<x>` modules add their package to
`environment.systemPackages`, which is wrapped; their other uses of the
package's store path (a unit, a generated script or configuration file)
are not. Wrap them yourself. In Home Manager
(`services.flameshot` is a Home Manager option):

```nix
services.flameshot.package = config.security.flatnix.wrapPackage pkgs.flameshot;
```

In NixOS, for a unit that starts an app:

```nix
systemd.user.services.myapp.serviceConfig.ExecStart =
  "${config.security.flatnix.wrapPackage pkgs.myapp}/bin/myapp";
```

A wrapper can be a module's `package`. Modules such as Home Manager's and
NixOS's `programs.firefox`, `programs.thunderbird` and `programs.vesktop`
call `package.override` or `package.overrideAttrs` to apply their
settings. On a wrapper these override the original package and wrap the
result again, with the same settings. The module's settings (Firefox
policies, for example) reach the app, and the result is still sandboxed.
The package's own functions that make a variant of it, such as
`withAddons` (Home Manager's `programs.anki`) or `withPackages`, also
return a wrapper. A variant with another name (`anki-with-addons`) keeps
the settings of the original's name (`apps.anki`), and evaluation knows
it as this configuration's own wrapper. Some of these modules also put the package into the
package lists, where it is already wrapped:

```nix
programs.firefox = {
  enable = true;
  package = config.security.flatnix.wrapPackage pkgs.firefox;
  policies.DisableTelemetry = true;
};
```

Inside NixOS, a wrapper of the NixOS module
(`osConfig.security.flatnix.wrapPackage pkgs.foo`) in Home Manager's
`home.packages` is installed as it is, with the system's settings. Home
Manager does not warn about it or wrap it again. Use Home Manager's own
`config.security.flatnix.wrapPackage` for the user's settings. The same
holds the other way round: a wrapper of a user's Home Manager module
(`config.home-manager.users.<name>.security.flatnix.wrapPackage pkgs.foo`)
in `environment.systemPackages` is installed as it is, with that user's
settings, for every user of the system.

### Raw store paths

Starting a program by its store path bypasses the wrapper. This includes a
systemd service with `ExecStart=${pkgs.foo}/bin/foo`, an autostart entry
that points into the unwrapped package, a compositor key binding
`exec ${pkgs.foo}/bin/foo` and a session variable such as `BROWSER`. Use
`config.security.flatnix.wrapPackage pkgs.foo` in such places:

```nix
xdg.configFile."sway/config".text = ''
  bindsym $mod+b exec ${config.security.flatnix.wrapPackage pkgs.firefox}/bin/firefox
'';
```

flatnix warns about the cases it can see at evaluation time: enabled user
units, every `environment.etc` and `home.file` entry (`xdg.configFile`
included), the session variables and the X session commands. Outside unit `ExecStart`s and autostart entries
only a path into the package's `bin`, `sbin` or `libexec` counts, so an
icon or a wallpaper does not warn. It names packages that are installed
sandboxed, and graphical apps from the curated alias table that are
installed nowhere. To keep a program unsandboxed on purpose, list it in
`exclude`.
[security-tradeoffs.md 5.5](security-tradeoffs/05-what-stays-unsandboxed.md#55-imperative-installs-and-raw-store-paths-bypass-flatnix)
has the full list.

### Imperative installs

Apps installed or started with `nix profile install`, `nix-env -i`,
`nix run` or `nix shell` run unsandboxed. A copy in a profile that comes
first wins over the wrapped one: on `PATH`, and through its desktop
entries and D-Bus services in `XDG_DATA_DIRS`. Install GUI apps through
the package lists, or wrap them with `config.security.flatnix.wrapPackage`.
`flatnix check` lists the copies that come first for your user:

```console
$ flatnix check
program firefox: /home/alice/.nix-profile/bin/firefox comes first on PATH and does not start through flatnix-run (sandboxed: /run/current-system/sw/bin/firefox)
```

It only reads files and exits with 1 when it finds such a copy. Desktop
entries are named by their desktop file ID, D-Bus services by their
`Name=` key.

### Running a package imperatively

`flatnix run` is the sandboxed counterpart of `nix run`. It is off by
default; turn it on with

```nix
security.flatnix.imperativeRun.enable = true;
```

Then try an app without installing it:

```console
$ flatnix run nixpkgs#gnome-text-editor
$ flatnix run .#my-app -- --some-argument
$ flatnix run --app-id org.gnome.TextEditor nixpkgs#gnome-text-editor
```

It builds the flake's package with the builder and the global settings of
your configuration (the X11 policy, Landlock, `hardening.*`, Spawn's
default access, `chromiumSandbox`, host theming and the others), then
starts the program that `nix run` would start (`meta.mainProgram`, else the
package name) inside the sandbox. Arguments after `--` go to the program.

What the run gets:

- **The strict profile.** No `apps.<name>` entry applies, and every
  program of the package is sandboxed, also one that the built-in
  excludes or the desktop-component detection would otherwise leave
  alone. If the wrapper still does not sandbox the program (a
  `buildFHSEnv` package with `fhs.enable = false`, for example),
  `flatnix run` refuses to run it.
- **The app ID `org.flatnix.run.<pname>`.** It never takes a Flathub entry
  or the package's own app ID from the package's files, because a flake
  from anywhere can ship any desktop file or metainfo. Its data is in
  `~/.var/app/org.flatnix.run.<pname>`, apart from an installed copy of the
  same app.
- **`--app-id <id>`** gives the run that app ID, as `apps.<name>.appId`
  does for an installed app. With a Flathub entry for the ID, the run gets
  that entry's permissions and shares the app's data in
  `~/.var/app/<id>`. Use it only for a package you trust to be that app.

Only flake installables work: a flake reference with an optional
attribute path (`nixpkgs#hello`, `.#app`, `github:owner/repo#pkg`,
`/path/to/flake`, `path:./dir`). The attribute path is looked up under
`packages.<system>` and `legacyPackages.<system>`; without one,
`packages.<system>.default` or `defaultPackage.<system>`. Flake `apps`
outputs, raw store paths, Nix files and `^output` selections are refused.
`--print-wrapper` builds and checks the wrapper and prints the program's
path instead of running it. The wrapper is not kept as a garbage-collection
root, as with `nix run`.

The configuration installs a small Nix file (`/etc/flatnix/wrap.nix`, or
`$XDG_DATA_HOME/flatnix/wrap.nix` with standalone Home Manager) and names
its store path in the `flatnix` command's configuration; the command
evaluates only that store path, never the link. The file refers to the
nixpkgs source your configuration is built with, so the system closure
grows by that source (a few hundred MB on disk; Nix may keep it anyway,
for example for the flake registry). The sandbox's tools (`bwrap`,
`xdg-dbus-proxy`, the shell and core utilities inside the sandbox) are the
same store paths your installed wrappers use. With Home Manager inside
NixOS the NixOS setting decides.

**Evaluation is pure, but not sandboxed.** `flatnix run` evaluates the
flake output with `nix eval` in Nix's pure mode, as `nix run` does, and
writes no lock file into a local flake. Pure mode stops the flake's Nix
code from reading your environment variables or a file by its absolute
path, and nixpkgs overlays or a `config.nix` in your home directory (or
named by `NIXPKGS_CONFIG` or `NIX_PATH`) are not read. It does not keep
your files from the flake: a flake can name any file or directory you can
read as an input (a `path:`, `git+file:` or `tarball+file:` URL, such as
`path:/home/<you>/.ssh`). Nix copies the input into the Nix store, which
every local user can read, and the flake's code can read it and send it
out, for example through a fixed-output derivation. `nix run` behaves the
same way. The flake's code also runs with your user's rights inside the
evaluator: it can fetch from the network and, through
import-from-derivation, build and run builders in Nix's build sandbox.
Run only flakes whose Nix code you would also give to `nix run`, and check
their `inputs` for local paths; what `flatnix run` adds is that the
program itself runs sandboxed.
[security-tradeoffs.md 5.7](security-tradeoffs/05-what-stays-unsandboxed.md#57-flatnix-run-sandboxes-the-program-not-the-evaluation)
has the details.

**`broadGrantsCheck = "error"`.** No `apps.<name>.acknowledgedBroadGrants`
applies to a run, so with the check on, `flatnix run --app-id <id>` fails
to build when the Flathub entry for `<id>` has a broad filesystem grant.
Install such an app through your configuration and acknowledge the grant
there.

#### An optional shell alias

flatnix does not change `nix run` for you. If you want your interactive
shell to use `flatnix run` for `nix run`, define it yourself, for example
in bash or zsh:

```sh
nix() {
  if [ "$1" = run ]; then shift; command flatnix run "$@"; else command nix "$@"; fi
}
```

This is a convenience, not a boundary. `command nix run`, scripts,
non-interactive shells, other shells, `nix shell`, `nix profile install`
and every program that starts `nix` itself bypass it and run the program
unsandboxed. It also sends command-line tools through `flatnix run`,
where they get the strict profile with no access to your files; call
`command nix run` for those. `flatnix run` takes none of `nix run`'s
options. `flatnix check` still finds what imperative
installs put first on `PATH`.

### Built-in excludes

Terminal emulators, desktop shells, file managers, editors and IDEs, FHS
game launchers (Lutris, Heroic, Bottles, steam-run and others; not Steam)
and admin tools are left unsandboxed by default (`lib/data/excludes.json`).
flatnix warns about installed editors, game launchers and admin tools that
this list excludes. List such a package in `exclude` to acknowledge the
warning, or in `extraPackagesToWrap` to sandbox it anyway.

### Packages that opt themselves out

A package with `passthru.flatnixSkip = true` is not wrapped. The package
decides this, not your configuration, so flatnix warns about every
installed package that sets it (flatnix's own helper packages excepted)
and the report marks it `CHECK`. List it in `exclude` to acknowledge the
warning, or in `extraPackagesToWrap` to sandbox it. The same holds for a
package that says it is a flatnix wrapper (`flatnixWrapped`) that your
configuration did not make, and the report marks every package that the
build passes through as such a wrapper
([security-tradeoffs.md 5.6](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping)).

[Security trade-offs §5](security-tradeoffs/05-what-stays-unsandboxed.md#5-what-stays-unsandboxed)
covers everything that stays unsandboxed.

## The Spawn portal

Some apps start processes through the Spawn method of
`org.freedesktop.portal.Flatpak`. flatnix answers it for flatnix apps with
its own copy of flatpak-portal, `flatnix-flatpak-portal.service`, and does
not touch a Flatpak installation. `spawn.enable` is on by default.

Spawn has two kinds of request:

- A *sub-sandbox* (`flatpak-spawn --sandbox`, Spawn with the `SANDBOX`
  flag) is strictly narrower than its caller: no home, no app data, no
  D-Bus, and only the display, sound and devices that the caller has and
  asks for. An app needs `apps.<name>.spawn = "sandbox"` or `"all"`. Apps
  in zypak mode get `sandbox` automatically.
- A *relaunch* (Spawn without `SANDBOX`) starts the same app with the same
  permissions, optionally with its own `/usr`. Steam's pressure-vessel uses
  this. An app needs `apps.<name>.spawn = "all"`.

The default access is `none`, set by `spawn.defaultAccess`. Flatpak allows
both kinds to every app. flatnix does not, because Flatpak has no
permission for Spawn, so nothing in an app's metadata says whether it needs
it. An app with `none` cannot call Spawn at all: the D-Bus proxy answers
with `org.freedesktop.DBus.Error.AccessDenied`, and that error in an app's
output means it needs `apps.<name>.spawn`. Some apps report it in their own
words instead; Steam stops at its first start with a dialog that it needs a
working flatpak-portal service. Evaluation warns about every sandboxed
multi-arch FHS environment (game launchers such as Steam) whose access is
`none` only because nothing set another; any `apps.<name>.spawn` value,
`"none"` included, silences that warning. An app with `sandbox` that asks
for a relaunch gets exit status 125, with an error that names
`spawn = "all"`.

Grant Spawn per app. The report marks every app with
`apps.<name>.spawn = "all"` with a `CHECK`, and every app that combines
Spawn with `allowUserNamespaces` with another, because its requests that
join the app's pid namespace are refused. `spawn.defaultAccess = "all"`
gives an evaluation warning, and the report's Spawn line names any
default access other than `none`
([security-tradeoffs.md §3.3](security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam)).

### Next to a real Flatpak

There can be only one owner of the bus name `org.freedesktop.portal.Flatpak`
per session. With `services.flatpak.enable`, the system's flatpak-portal
owns it, and flatnix gives way: Spawn for flatnix apps is off, with a
warning. flatnix's own service is not installed and Flatpak is untouched.
flatnix gives way because adding `services.flatpak.enable` to a working
configuration must not break its build or activation. Standalone Home
Manager does the same when activation finds a host Flatpak's portal:
activation prints the warning and succeeds.

flatnix apps that start processes through Spawn then cannot (their Spawn
calls fail). Other apps and real Flatpak apps are unaffected. The report
says `Spawn (apps starting sandboxed helper processes): off (Flatpak enabled, see warning)` and marks the apps that ask
for Spawn.

You have two choices:

- `spawn.interceptFlatpakPortal = true` gets Spawn anyway. The system's
  flatpak-portal then starts `flatnix-spawn`, which passes real Flatpak
  apps' Spawn calls to the real `flatpak` unchanged. This is opt-in so
  that real Flatpak apps' Spawn calls never pass through `flatnix-spawn`
  unless you ask for it.
- `spawn.enable = false` silences the warning.

An explicit `spawn.enable = true` next to Flatpak, without the
interception, is an evaluation error (standalone Home Manager: an
activation error).

A package that brings its own `org.freedesktop.portal.Flatpak` service
without `services.flatpak.enable` (for example `flatpak` in
`environment.systemPackages` or in a user's packages) fails the NixOS build
with the choices.

[Security trade-offs 3.2 and 3.3](security-tradeoffs/03-portals-and-process-creation.md#32-spawn-on-by-default-and-what-happens-next-to-flatpak)
describe the risks, and [`spawn.md`](spawn.md) §2.2 the wiring.

### After changing the Spawn configuration

After a switch that changes the Spawn configuration, restart the portal:

```sh
systemctl --user restart flatnix-flatpak-portal
```

On NixOS with `interceptFlatpakPortal` the unit is `flatpak-portal`.
Standalone Home Manager always uses `flatnix-flatpak-portal`. Instead of
restarting it, you can wait until the portal exits by itself.

## Home Manager

Inside NixOS nothing else is needed. When Home Manager's NixOS module is
imported, flatnix adds its Home Manager module to
`home-manager.sharedModules`, and it inherits the NixOS settings.

### Standalone Home Manager

Import the module in your Home Manager configuration, or start from the
template, `nix flake init -t github:WitteShadovv/flatnix#home-manager`:

```nix
homeConfigurations.me = home-manager.lib.homeManagerConfiguration {
  modules = [ flatnix.homeManagerModules.default { security.flatnix.enable = true; } ];
  # ...
};
```

On a distribution other than NixOS, check the host requirements first:
unprivileged user namespaces, which Ubuntu 23.10 and later restrict
([trade-off 1.4](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)
compares the two ways to allow them), and an xdg-desktop-portal
([FAQ](faq.md#does-it-work-with-home-manager-on-another-distribution)).

Standalone Home Manager has no `/etc/flatnix/host.json`. The launcher then
computes host closures (GPU drivers, fonts) with `nix-store -qR` the first
time and caches them in `$XDG_RUNTIME_DIR/.flatnix/cache`.

Standalone Home Manager cannot see whether the system runs
xdg-desktop-portal. The launcher warns at start-up when the document portal
is missing.

### The `home-manager` flake input

flatnix's flake input `home-manager` is used only by its own `checks`, and
Nix never downloads it for a configuration that uses flatnix. If your flake
has a `home-manager` input, add
`inputs.flatnix.inputs.home-manager.follows = "home-manager";` so that your
`flake.lock` has one Home Manager; without one, `follows = "";` keeps the
entry out of your `flake.lock`.

## Without flakes

flatnix is documented and tested as a flake. The NixOS module itself is a
plain file, `modules/nixos.nix`, that needs no flake inputs, so a
configuration without flakes can import it from a fetched copy of the
repository:

```nix
# configuration.nix
let
  flatnix = fetchTarball {
    url = "https://github.com/WitteShadovv/flatnix/archive/v0.1.0.tar.gz";
    # sha256 = "...";  # pin it: Nix prints the hash on the first build
  };
in
{
  imports = [ "${flatnix}/modules/nixos.nix" ];
  security.flatnix.enable = true;
}
```

niv and npins work the same way: import `modules/nixos.nix` from the
fetched source. Only evaluation of such a configuration is checked, by
hand; CI does not test it. The library (`lib/`) and the Home Manager
module (`modules/home-manager.nix`) are plain files as well, but no
non-flake use of them has been tried.

## Binary cache

CI pushes flatnix's own build outputs (the launcher, the seccomp filters,
zypak, the wrapper builder) to a public Cachix cache, so that you need not
compile them yourself, as far as your nixpkgs matches:

```nix
# configuration.nix
nix.settings = {
  extra-substituters = [ "https://flatnix.cachix.org" ];
  extra-trusted-public-keys = [
    "flatnix.cachix.org-1:aDLX6uPyn/DTGDF1jkF57T3enlXIj9NCMOYDjrR9988="
  ];
};
```

`nix.settings` takes effect only after a rebuild. For the first rebuild,
pass the cache on the command line:

```sh
sudo nixos-rebuild switch --flake .#myhost \
  --option extra-substituters https://flatnix.cachix.org \
  --option extra-trusted-public-keys flatnix.cachix.org-1:aDLX6uPyn/DTGDF1jkF57T3enlXIj9NCMOYDjrR9988=
```

Nix uses a substituter from the command line only for root and for users
in `nix.settings.trusted-users`. Run as your own user (for example
`nixos-rebuild build-vm` without `sudo`), the `--option` lines are ignored
with a warning unless you are trusted.

### When the cache hits

The modules build the launcher, the seccomp filters and zypak from your
system's `pkgs`. A store path is in the cache only if CI built it from
the same nixpkgs revision. CI builds two (`.github/workflows/ci.yml`,
`scripts/ci-build`):

- **The flake's own `flake.lock`** (nixos-unstable), on every pull request,
  push to `main` and daily run. flatnix's lock is updated about once a
  month (`.github/dependabot.yml`), so it
  is usually older than the nixos-unstable you update to. With
  `inputs.nixpkgs.follows = "nixpkgs"`, as in the quick start, your
  nixpkgs is your own lock's, and on nixos-unstable the cache rarely hits.
- **The head of the NixOS release CI tests** (currently nixos-26.11,
  [Platforms and NixOS releases](compatibility.md#platforms-and-nixos-releases)),
  resolved at the start of each run, and once a day by the scheduled run.
  If your lock points at the same commit of that release branch, the cache
  hits; the branch moves a few times a week, so a lock that is a day or
  two old often matches and an older one often does not.

What does not hit is built locally on the first rebuild:

- the launcher, `flatnix-run` with its sibling programs (Rust): the
  largest part, a few minutes on a typical desktop;
- zypak (C++) and the seccomp filter generator (C, with libseccomp),
  shorter;
- the Flathub database, `flatnix-migrate` and the wrapper builder, which
  copy files or are Python scripts and need no compiler.

The wrappers, their profiles, the app index and the report are small and
always built locally (`preferLocalBuild`), cache or not
([`performance.md`](performance.md)).

To always get cache hits, drop `inputs.nixpkgs.follows` and take the
packages from flatnix's own outputs, which are built from its own lock.
This adds a second glibc and its dependencies to your closure:

```nix
# in a module in flake.nix, such as the one in the README's quick start,
# where `flatnix` and `pkgs` are in scope
security.flatnix = {
  package = flatnix.packages.${pkgs.stdenv.hostPlatform.system}.flatnix-run;
  seccompFilters = flatnix.packages.${pkgs.stdenv.hostPlatform.system}.seccomp-filters;
  zypakPackage = flatnix.packages.${pkgs.stdenv.hostPlatform.system}.zypak;
};
```

The flake declares no `nixConfig`: Nix would ask whether to trust it on
every `nix develop`, which hangs non-interactive callers such as direnv,
and it ignores substituters from a flake unless you are in
`trusted-users`.

## Moving existing app data

A sandboxed app keeps its settings and data in `~/.var/app/<appId>`, as it
would under Flatpak:

| Variable | Directory |
|---|---|
| `$XDG_CONFIG_HOME` | `~/.var/app/<appId>/config` |
| `$XDG_DATA_HOME` | `~/.var/app/<appId>/data` |
| `$XDG_CACHE_HOME` | `~/.var/app/<appId>/cache` |
| `$XDG_STATE_HOME` | `~/.var/app/<appId>/.local/state` |

A Flathub Flatpak with the same app ID uses the same directory. So every
app starts empty the first time it runs sandboxed. What it wrote
to `~/.config/<x>` before is still there, but the app no longer sees it.
flatnix does not move or share that data by itself. `flatnix-migrate`,
installed with the module, copies the parts you choose:

```sh
flatnix-migrate --list                         # the installed flatnix apps
flatnix-migrate example ~/.config/example      # shows the plan, asks before copying
flatnix-migrate --yes example ~/.config/example ~/.local/share/example
```

`flatnix-migrate` knows nothing about particular apps. Which paths an app
uses is up to you: check its documentation, or what it wrote before.

If the app's ID changed (a flatnix or database update, or a changed
`apps.<name>.appId`), its data is in the old ID's directory.
`flatnix-migrate --from-app-id <old ID> <app>` copies all of
`~/.var/app/<old ID>` into the app's directory, with the same plan, the
same question and the same rules as below. The old directory is left as it
is ([updates.md 3.3](updates.md#33-when-an-apps-id-changes)).

### Choosing the app and the paths

The app is named by its app ID, its package name or one of its program
names. `flatnix-migrate` looks it up in the app index of your
configuration: `/etc/flatnix/apps.json` on NixOS, with a section per user.
Standalone Home Manager installs its own index and also reads that file. An
index or a profile that does not resolve into the Nix store is ignored, so a
file planted in your home directory cannot redirect the copy.

Each path goes where the app looks for it, below `~/.var/app/<appId>`:

| Host path | Destination |
|---|---|
| `$XDG_CONFIG_HOME/<x>` (`~/.config/<x>`) | `config/<x>` |
| `$XDG_DATA_HOME/<x>` (`~/.local/share/<x>`) | `data/<x>` |
| `$XDG_CACHE_HOME/<x>` | `cache/<x>` |
| `$XDG_STATE_HOME/<x>` | `.local/state/<x>` |

Another path in your home directory (`~/.<x>`) is accepted only if the
app's permissions persist it (`--persist=.<x>`, which keeps it in
`~/.var/app/<appId>/.<x>`). `--to <dir>` chooses the destination below
`~/.var/app/<appId>` yourself, for one path at a time.

`flatnix-migrate` refuses paths that the app does not read from its own
directory:

- a path covered by an `xdg-config/<x>`, `xdg-data` or `xdg-cache` grant,
  which binds the host's directory over the app's own;
- a persisted path of an app with `home` or `host` access, which sees the
  host's file itself.

### How it copies

- **It copies.** The host copy is not changed, moved or bound into the
  sandbox. Later changes on either side stay on that side.
- **It asks.** It prints the plan: what goes where, the number of files,
  directories and links, the size, and existing files. It copies only after
  you answer `y` on a terminal, or with `--yes`. Without a terminal, or
  with `--dry-run`, nothing is copied.
- **It keeps existing files.** The app may have written its own defaults on
  its first start. A file that exists in the app's directory is replaced
  only with `--force`, and without it nothing at all is copied. Directories
  are merged. The check happens before copying: if the copy fails part way
  (a full disk, or the app writing at the same time), what was copied until
  then stays, and nothing is rolled back.
- **It copies symbolic links as links**, with the same target, and never
  follows them. A link that points outside what is copied (an absolute
  path, `../..`, a dotfile manager's link into another directory) usually
  points to something the sandbox does not contain, and the plan lists each
  one. To copy what such a link points to, name the target and choose the
  destination with `--to`.

The app's directory is writable by the app, so `flatnix-migrate` opens
nothing there through a symbolic link. A link at `~/.var/app/<appId>` or at
its `config`, `data`, `cache` or `.local/state` directory is refused.
Without `--force` a link anywhere in the destination is refused. With
`--force` a link inside the copied tree is replaced by a directory or a
file, never written through.

### Before you copy

- Close the app first. Copying under a running app can mix old and new
  files.
- Copy from host locations. The source's directories are resolved when the
  plan is made and opened without following links when copying, so one
  that became a symbolic link in between stops the copy. Still, a source
  that a sandboxed app can write (another app's directory, named with
  `--to`) holds what that app put there.
- The permissions are those of the installed profile. Grants added only at
  launch (the experimental `runtimeOverrides`) are not seen, so such a path
  may be copied although the app reads the host's own.

## Sharing data with unsandboxed programs

A writable filesystem grant lets the sandboxed app change host files that
other programs, unsandboxed ones included, also use. If such a program
trusts what it finds there, the app can change what that program does: a
script in a directory on your `PATH` (`~/.local/bin`), a plugin, extension,
theme or configuration that an unsandboxed program loads
(`~/.local/share/<x>`, `~/.config/<x>`), or a document it opens later. That
is a way out of the sandbox, under Flatpak as under flatnix.

flatnix leaves out of the Flathub permissions the grants of well-known
locations that the host runs code from by itself: autostart, systemd user
units, shell start-up files, a compositor's configuration and its IPC
socket (Hyprland's, sway's, niri's, i3's), and the others in
[trade-off 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub).
Flathub's other grants are applied, including narrow ones that a
particular host program may load code or commands from, such as a
directory a tool reads plugins from. The report marks the broad ones:
`host` and `host-root` with `CHECK: not meaningfully sandboxed`, even
read-only ([trade-off 6.2](security-tradeoffs/06-host-exposure.md#62-filesystemshost-and-host-root));
a writable `home`, `xdg-config` or `xdg-data` with
`NOTE: write access to your home`; the others with `NOTE`. Check the
Flathub permissions of an app before you trust it, and narrow them with
`apps.<name>.permissions` (`--nofilesystem=...`).

flatnix also applies every grant you add yourself. Which unsandboxed
program uses which path is not known when the configuration is built, so
the report marks the grants you add.

### Writable grants into your home directory

The report marks every writable grant into your home directory (`home`,
`host`, `host-root`, `~/...`, `xdg-*` except `xdg-run`, and absolute
paths under `/home`, `/root` or `/var/home`, or `/var` itself) that
`apps.<name>.permissions` or `apps.<name>.extraBinds` add, with
`NOTE: writable home grant added by security.flatnix.apps.<name>...`. It lists them under
"Writable home grants added by this configuration" (`userHomeGrants` in
`report.json`).

Not marked: read-only grants, grants revoked by a later entry, and grants
outside the home directory. An absolute path counts when its first
component is `home` or `root` (`--filesystem=/home/alice/.local/bin`, an
`rw` `extraBinds` source `/home/alice/x`), whichever user's home it is in,
and when it is `/var`, `/var/home` or a path under `/var/home` (systems
where `/home` links to `/var/home`); `/homework` does not. An absolute path
into a home directory elsewhere (`users.users.<name>.home` outside these)
is not recognised as one, so spell home paths with `~/`.

### Grants into the runtime directory

The report also marks every grant into the runtime directory
(`xdg-run/<x>`, `/run/user/<uid>/<x>`, an `extraBinds` source in
`$XDG_RUNTIME_DIR`) that `apps.<name>.permissions` or
`apps.<name>.extraBinds` add, read-only ones included, with
`NOTE: runtime-directory grant added by security.flatnix.apps.<name>...`. `host` and
`host-root` count too, in any mode: they bind the host's `/`, your runtime
directory included, at `/run/host/root`. Their row shows
`CHECK: not meaningfully sandboxed` for them in place of this line and the
writable home line. The report lists them under
"Runtime-directory grants added by this configuration" (`runtimeDirGrants`
in `report.json`).

Read-only grants are marked here because the sockets there belong to host
services, and a read-only bind does not keep the app from connecting to
them. A service that starts programs on request is a way out of the
sandbox. A compositor's IPC socket is one: Hyprland's (`xdg-run/hypr`),
sway's (`xdg-run/sway-ipc.*`), niri's (`xdg-run/niri.*`) and i3's
(`xdg-run/i3`) get
`NOTE: compositor IPC socket: runs programs outside any sandbox` instead
of the generic line.

### What to do with a marked grant

- Prefer a read-only grant (`:ro`) or the FileChooser portal (no grant).
- Grant the narrowest directory the app needs, not its parent.
- Do not grant a directory that an unsandboxed program loads code, plugins
  or settings from, or one on your `PATH`.
- To exchange files with another program, use a directory that holds only
  data, and open what the app wrote there with care.

## Using the library without the modules

```nix
# wrap one package with your own pkgs
flatnix.lib.wrapPackage { inherit pkgs; package = pkgs.gnome-calculator; }

# the whole library (wrapPackage, mkWrapFn, report, parseFinishArgs and more)
(flatnix.lib.mkFlatnix pkgs).wrapPackage {
  package = pkgs.swayimg;
  permissions = [ "--filesystem=xdg-pictures:ro" ];
}
```

`overlays.default` adds `flatnix-run`, `flatnix-mkprofile`,
`flatnix-seccomp-filters`, `flatnix-flathub-db` and `flatnixLib` to a
package set. The modules do not need the overlay. The library's arguments
are documented in [`lib/README.md`](../lib/README.md) and
[`interfaces.md`](interfaces.md) §4.
