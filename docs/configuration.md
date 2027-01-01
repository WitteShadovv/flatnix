# Configuring flatnix

Use this page to change what an app may reach, which packages are sandboxed
and the global defaults. Common tasks come first, then every option.

All options live under `security.flatnix`. The NixOS module and the Home
Manager module use the same names. `nix build .#options-doc` builds the full
reference with every option's description.

## Common tasks

In `apps.<name>`, `<name>` is the package name (`lib.getName`), such as
`firefox` or `gimp` ([Per-app overrides](#per-app-overrides)). After a
change, rebuild and check the app's lines in the report
([Reading the report](troubleshooting.md#reading-the-report)).

**Give an app access to a folder.** Use Flatpak's syntax. `:ro` makes the
folder read-only:

```nix
security.flatnix.apps.gimp.permissions = [ "--filesystem=~/Pictures/scans:ro" ];
```

A writable grant into your home directory lets the app change files that
unsandboxed programs use. The report marks such grants. Read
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

**Give an unknown app its Flathub permissions.** If flatnix can't match an
app to Flathub, the app gets the strict profile: no network, no bus names
and no host files. That is the default, `defaultPolicy = "strict"`. If the
app is on Flathub, name its ID:

```nix
security.flatnix.apps.myapp.appId = "org.example.MyApp";
```

**Confirm an app's ID.** Sometimes flatnix matches an app to Flathub but
can't confirm the ID. The app then runs without Flathub's broad grants and
the report says `CHECK: app ID <id> not confirmed`. If the package is that
app, set the line the report gives
([Confirming an app ID](#confirming-an-app-id)).

**Leave one app unsandboxed.** Set `apps.<name>.enable = false` or list the
app in `exclude`.

**Sandbox only some apps.** Set `onlyListedApps = true` and list each app with
`apps.<name>.enable = true` ([Sandbox only some apps](#sandbox-only-some-apps)).

**Give an app X11 back** on a Wayland session. Set
`apps.<name>.x11 = "flatpak"` ([Apps that need X11](apps.md#apps-that-need-x11)).

**Let an app start sub-sandboxes or relaunch itself.** Set
`apps.<name>.spawn` to `"sandbox"` or `"all"` ([The Spawn portal](#the-spawn-portal)).

**Copy an app's old settings into its sandbox.** Run `flatnix-migrate`
([Moving existing app data](#moving-existing-app-data)).

## Options

### General

| Option | Default | Meaning |
|---|---|---|
| `enable` | `false` | Wrap GUI apps. |
| `onlyListedApps` | `false` | Wrap only the apps that `apps.<name>` or `extraPackagesToWrap` lists. See [Sandbox only some apps](#sandbox-only-some-apps). |
| `defaultPolicy` | `"strict"` | What apps without a Flathub match get. `strict` gives them the strict profile. `unsandboxed` leaves them unwrapped, but not those you list with `onlyListedApps`. |
| `apps.<name>` | `{ }` | Per-app overrides, see [Per-app overrides](#per-app-overrides). |
| `exclude` | `[ ]` | Never wrap these (package names or packages). |
| `useBuiltinExcludes` | `true` | Apply the curated list `lib/data/excludes.json`. |
| `extraPackagesToWrap` | `[ ]` | Wrap and install these. This overrides the heuristics, the built-in excludes, `passthru.flatnixSkip` and the shape of a wrapper made elsewhere. `exclude` still wins. |
| `desktopComponents` | `"sandboxed"` | Detected desktop components such as bars, launchers and notification daemons. `sandboxed` sandboxes them and lists them in the report. `unsandboxed` leaves them all unwrapped. To run one you trust unsandboxed, list it in `exclude`. `report-only` is the deprecated name of `sandboxed`. See [security-tradeoffs.md 5.1](security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals). |
| `userLaunchers` | `[ ]` | Launcher packages your configuration wrote, trusted like the configuration. Home Manager's `xdg.desktopEntries` are recognised without this. |
| `warnBroadGrants` | `false` | Print one warning that lists the apps with a broad Flathub filesystem grant, such as `home`, `host` or the whole `xdg-config`. |
| `warnIgnoredConfig` | `true` | Warn about configuration files that Home Manager (`programs.*`, `xdg.configFile`) or NixOS (`environment.etc`) writes for a sandboxed app where the app does not read them. See [A sandboxed app ignores my configuration](troubleshooting.md#a-sandboxed-app-ignores-my-configuration). |
| `broadGrantsCheck` | `"off"` | `"error"` fails the build of every app that keeps a broad Flathub filesystem grant you have not acknowledged. See [Narrowing broad grants](#narrowing-broad-grants). |
| `cves.enable` | `false` | Install `flatnix cves`. It lists known vulnerabilities in each app's package closure next to its broad grants. It runs vulnix and only when you call it. `cves.package` picks vulnix. See [cves.md](cves.md). |
| `strictness` | `"flathub"` | `"narrowed"` replaces broad Flathub filesystem grants with narrow ones. The rules are in `lib/data/narrowing.json`. See [Narrowing by rule](#narrowing-by-rule-strictness--narrowed). |
| `permissionOrigins` | `false` | Record in each profile what every permission layer set. `flatnix permissions <appId>` then shows where each permission comes from. Changes no permission. See [Where a permission comes from](#where-a-permission-comes-from). |
| `databaseMaxAgeDays` | `90` | Warn when the Flathub database is this many days older than the nixpkgs you build with. Evaluation never reads the clock. `flatnix doctor` checks the same limit against the current date. `null` turns it off. See [Updates](updates.md). |
| `permissionChanges.onActivation` | `true` | On activation, print the sandboxes that the new generation widens, narrows, adds or removes. |
| `permissionChanges.baseline` | `null` | A reviewed copy of `/etc/flatnix/permissions.json`. Evaluation warns when an app's Flathub permissions differ from it. |
| `permissionChanges.baselineCheck` | `"warn"` | What a difference from the baseline does: `warn`, or `error` for a failed assertion. |
| `fhs.enable` | `true` | Sandbox `buildFHSEnv` packages in FHS mode. `false` passes them through unsandboxed. |
| `fhs.x11` | `"policy"` | X11 for FHS-mode apps that declare Wayland and X11. With `policy` the `x11` policy decides, as for every app. With `declared` they keep the X11 they declare under `wayland-preferred`. See [trade-off 2.4](security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11). |
| `imperativeRun.enable` | `false` | Enable `flatnix run <installable>`. It builds a flake's package with this configuration's settings and runs it sandboxed. See [Running a package imperatively](#running-a-package-imperatively). |

### Sandbox

| Option | Default | Meaning |
|---|---|---|
| `hardening.readOnlyRoot` | `true` | `--remount-ro /`, with `$HOME` as a tmpfs. |
| `hardening.ioUring` | `"allow"` | `allow` permits io_uring, as Flatpak does. `deny` adds a second seccomp filter that makes `io_uring_setup`, `io_uring_enter` and `io_uring_register` return `ENOSYS`. See [trade-off 1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring). |
| `wayland.securityContext` | `"auto"` | Wayland security-context-v1, one setting for every app. `auto` uses the context when the compositor offers it and the raw socket otherwise. With `require`, apps with Wayland access refuse to start without it, also in X11 sessions. `off` never uses it. Apps with `allowUserNamespaces` warn on the raw socket under `auto`. Only `require` guarantees them the context. See [trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket). |
| `x11` | `"wayland-preferred"` | The X11 policy: `flatpak`, `wayland-preferred` or `deny` (below). |
| `landlock` | `"auto"` | Landlock scoping of abstract Unix sockets and signals: `auto`, `require` or `off`. |
| `systemdScope` | `true` | One transient systemd scope per app instance. |
| `documentPortal` | `true` | The document portal mount and file forwarding. |
| `a11yBus` | `true` | Proxy the accessibility bus. |
| `hostClosureFallback` | `"nix-store"` | What the launcher does with a host store path that is missing from `host.json`. `nix-store` runs `nix-store -qR` once and caches the result. `none` binds the path alone. |
| `runtimeOverrides` | `false` | Read `flatpak override`-style files from `/etc/flatnix/overrides` and `~/.local/share/flatnix/overrides` at launch. |
| `notifyBlocked` | `false` | Show a desktop notification when the session bus proxy refuses an app a D-Bus name. It includes the Nix line that would grant the name. Per app: `apps.<name>.notifyBlocked`. See [Notifications for refused D-Bus names](#notifications-for-refused-d-bus-names). |
| `dconf.enable` | `false` | Handle dconf as Flatpak does. Apps get the host's defaults and locks for their own settings path and the `paths` of their `[X-DConf]` entry, at `/etc/glib-2.0/settings`. On an app's first start, the user's values under its `migrate-path` are copied. See [trade-off 4.17](security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path). |

The values of `x11`:

- `flatpak`: X11 as the app's permissions declare it.
- `wayland-preferred`: no X11 for apps that declare Wayland while Wayland
  is available. Apps that the build shows to be X11-only clients, or forced
  to X11 by a toolkit backend setting, keep it. Other apps that need X11
  break. See [Apps that need X11](apps.md#apps-that-need-x11). For apps that
  share the network, this policy needs Landlock (Linux 6.12 or later).
  Without Landlock the launcher warns and starts the app anyway.
- `deny`: no X11 for any app. Apps that share the network need Landlock.

### Portals and Spawn

| Option | Default | Meaning |
|---|---|---|
| `spawn.enable` | `true` | Spawn for flatnix apps, through flatnix's own `flatnix-flatpak-portal.service`. |
| `spawn.defaultAccess` | `"none"` | Spawn access of apps without `apps.<name>.spawn`: `none`, `sandbox` or `all`. |
| `spawn.interceptFlatpakPortal` | `false` | Opt-in: the system Flatpak's `flatpak-portal.service` starts `flatnix-spawn` instead. |
| `spawn.maxInstances` | `256` | Live sub-instances per app instance. |
| `spawn.realFlatpak` | from `services.flatpak` | Where `flatnix-spawn` passes Spawn calls of real Flatpak apps. Only used with `interceptFlatpakPortal`. |
| `spawn.flatpakPortalPackage` | `pkgs.flatpak` | Provides the portal binary for flatnix's own portal unit. |
| `flatpakShim.enable` | `null` | The `flatpak` shim for `flatpak run` lines that portals write. `null` turns it on unless `services.flatpak.enable` is set. |

[The Spawn portal](#the-spawn-portal) explains the Spawn options. The shim
and the DynamicLauncher portal are described in
[Background apps, autostart and launchers](desktop-integration.md#background-apps-autostart-and-launchers).

With `services.flatpak.enable`, Spawn is off with a warning unless you
choose otherwise ([Next to a real Flatpak](#next-to-a-real-flatpak)).

`spawn.interceptFlatpakPortal` needs `services.flatpak.enable`. Without it,
the option is ignored with a warning. Standalone Home Manager needs
`spawn.realFlatpak` instead. Spawn calls from real Flatpak apps go to the
real `flatpak` unchanged.

`flatpakShim.enable = true` turns the shim on next to Flatpak too. `false`
turns it off without a warning. Standalone Home Manager with the default
`null` installs the shim, but a host `flatpak` takes every call.

### Chromium and Electron

| Option | Default | Meaning |
|---|---|---|
| `chromiumSandbox.browsers` | `null` | Chromium-family browsers: `zypak`, `disabled` or `unsandboxed-app`. `null` means `zypak` when Spawn is available (`spawn.available`) and `unsandboxed-app` otherwise. |
| `chromiumSandbox.electron` | `null` | Electron apps, same values. `null` means `zypak` when Spawn is available and `disabled` otherwise. |
| `zypakPackage` | built from flatnix's source with your `pkgs` | zypak, for apps in zypak mode. |

[Chromium and Electron apps](apps.md#chromium-and-electron-apps) explains
the three modes.

### Theming

| Option | Default | Meaning |
|---|---|---|
| `hostTheming` | `true` | Give apps read-only access to the host's GTK themes, `~/.themes`, `~/.icons`, toolkit configuration and selected Qt theme plugins. Per app: `apps.<name>.hostTheming`. |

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
| `warnHostX11Exposure` | `true` | Warn when sandboxed apps with the network could reach X11 over TCP. That happens when sshd forwards X11 (`services.openssh.settings.X11Forwarding`) or `services.xserver.displayManager.xserverArgs` leave TCP on (`-listen tcp`). See [Security trade-offs 2.2](security-tradeoffs/02-display.md#22-x11-over-tcp). |
| `homeManager.enable` | `true` | Add the Home Manager module to `home-manager.sharedModules`. |
| `extraHostClosureRoots` | `[ ]` | Extra roots for `/etc/flatnix/host.json`. |
| `audio.playbackOnlyServer.enable` | `true` when an `apps.<name>.audio` is `"playback-only"` | Run the playback-only PulseAudio server for every user ([Audio: playback only](#audio-playback-only)). Set it for apps that only Home Manager sets to `"playback-only"`. |

### Packages and read-only options

| Option | Default | Meaning |
|---|---|---|
| `package`, `database`, `seccompFilters` | built from flatnix's source with your `pkgs` | The launcher, the Flathub database and the seccomp filters. |
| `wrapPackage` | read-only | The configured wrap function, for packages set elsewhere. |
| `flatpakShim.active` | read-only | Whether the shim serves flatnix apps. |
| `spawn.available` | read-only | Whether Spawn is wired. `false` when flatnix gave way to Flatpak. `apps.<name>.spawn`, such as Steam's `"all"`, works only when this is `true`. |
| `spawn.status` | read-only | The reason, as the report prints it. |
| `spawn.yielded` | read-only | Whether Spawn is off because flatnix gave way to Flatpak. `flatnix doctor` warns then. |

## Sandbox only some apps

By default flatnix sandboxes every GUI app in your package lists. With
`onlyListedApps` it sandboxes the apps you list and leaves the rest alone.
This is a complete configuration for one browser:

```nix
{ pkgs, ... }:
{
  security.flatnix = {
    enable = true;
    onlyListedApps = true;
    apps.firefox.enable = true;
  };

  environment.systemPackages = [ pkgs.firefox ];

  # leave this out on GNOME and KDE Plasma, which set up the portal
  xdg.portal = {
    enable = true;
    extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
    config.common.default = "*";
  };
}
```

An app is listed when `apps` has an entry with its package name. Any entry
counts, so `apps.firefox.permissions = [ ... ];` lists Firefox too. An entry
with `enable = false` does not. Packages in `extraPackagesToWrap` are listed
as well.

Every other package stays the same derivation as without flatnix and runs
unsandboxed. That includes the apps you install later. The exceptions are the
packages that a listed one installs along with itself
(`propagatedUserEnvPkgs`), which are sandboxed too. flatnix still installs its
own parts, such as the `flatnix` command and the Spawn portal. `flatnix report`
shows the listed apps and how many packages were left alone.

What to know about the list:

- Use the package name, such as `firefox`. An app ID such as
  `org.mozilla.firefox` lists nothing, because Nix doesn't know it before the
  build. Evaluation warns about it and names the package if it finds one.
- The entry covers the app wherever it is installed, for example by
  `programs.firefox.enable`. Other versions and overrides keep the package
  name. `firefox-bin` is another name and needs its own entry. An entry that
  matches no installed package gives a warning.
- `exclude` and the [built-in excludes](#built-in-excludes) still apply. If you
  list an app that one of them leaves out, evaluation warns.
  `extraPackagesToWrap` sandboxes a program of the built-in list.
- flatnix looks for a desktop entry. A listed package without one, such as a
  terminal program, runs unsandboxed and has a `CHECK` in the report. Add it to
  `extraPackagesToWrap` or give it a [CLI sandbox](cli-sandbox.md).
- A launcher, script or user unit that starts the app by its store path runs it
  unsandboxed. An autostart item made from the plain package can do so too. Use
  [the wrapper](#packages-installed-through-other-options) there. Evaluation
  warns about those it finds. It doesn't look into a `pkgs.writeShellScript`
  that a unit or script runs and doesn't recognize another build of the app.
  An entry in `exclude` silences the warning about a package.
- With Home Manager inside NixOS, the NixOS entries also count for
  `home.packages`. An entry in Home Manager counts only for that user's
  `home.packages`. If a user sets `security.flatnix.enable = false` in Home
  Manager, the listed apps in that user's `home.packages` stay unsandboxed.

`config.security.flatnix.wrapPackage` still wraps every package you pass to
it. It needs no entry. If the same app is also installed as a plain package,
for example by a NixOS module, evaluation warns. An entry covers both.

[Trade-off 5.9](security-tradeoffs/05-what-stays-unsandboxed.md#59-only-listed-apps-onlylistedapps)
helps you choose between the two modes.

## Per-app overrides

A key of `security.flatnix.apps` is a package name or an app ID. Package
names (`lib.getName`) are matched at evaluation time. App IDs contain a dot
and are matched at build time. When both match an app, the package-name
entry is applied last.

Prefer package-name keys. App IDs are only known when a wrapper is built, so
every app-ID key is passed to every wrapper, even one that matches nothing.
Adding or changing one rebuilds all wrappers. On a desktop that is about 200
small derivations, against about 15 for a package-name key. An unknown
package-name key gets a "did you mean" warning. App-ID keys are not checked,
except [with `onlyListedApps`](#sandbox-only-some-apps).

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
| `appId` | `null` | Force the app ID. Only for package-name keys. A Flathub ID set here is confirmed, so the app gets the entry's broad grants too ([Confirming an app ID](#confirming-an-app-id)). |
| `permissions` | `[ ]` | Flatpak finish-args, applied in order on top of the Flathub or strict permissions ([Permission syntax](#permission-syntax)). |
| `replacePermissions` | `false` | Start from an empty context instead of the Flathub entry or the strict profile. |
| `extraBinds` | `[ ]` | Extra bind mounts, not written to `/.flatpak-info` ([Extra binds](#extra-binds)). Prefer `--filesystem=` permissions, which portals understand. |
| `environment` | `{ }` | Variables set in the sandbox. `null` unsets one. |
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
| `strictness` | `null` | This app's `strictness`: `"narrowed"` or `"flathub"`. `null` uses the global option ([Narrowing by rule](#narrowing-by-rule-strictness--narrowed)). |
| `ephemeral` | `false` | Every instance starts with a fresh, empty `~/.var/app/<appId>` that is deleted at exit ([Ephemeral runs](#ephemeral-runs)). |
| `limits` | `{ }` | Memory, CPU, I/O and task limits of the app's systemd scope ([Resource limits](#resource-limits)). |
| `notifyBlocked` | `null` | A desktop notification for refused D-Bus names of this app ([Notifications for refused D-Bus names](#notifications-for-refused-d-bus-names)). `null` uses the global `notifyBlocked`. |
| `network` | `null` | `"no-loopback"` gives the app a private network namespace through pasta, without the host's loopback. `"no-lan"` also takes away the LAN. `null` or `"host"` is the host's namespace ([Network control](#network-control)). |
| `audio` | `null` | With `"playback-only"` the app plays sound through a separate, restricted PulseAudio server. It can't record, see microphones or control other streams, and gets no `/dev/snd`. Needs NixOS with PipeWire. `null` or `"full"` is the profile's sound access, as in Flatpak ([Audio: playback only](#audio-playback-only)). |

In Home Manager inside NixOS, these entries are merged over the NixOS
`security.flatnix.apps`. A Home Manager entry replaces the whole NixOS entry
with the same key. Evaluation names the NixOS settings that are lost that
way. To keep them, repeat them in the Home Manager entry
([trade-off 4.21](security-tradeoffs/04-identity-permissions-and-data.md#421-home-manager-apps-entries-replace-nixos-ones)).

[Inspecting the effective permissions](troubleshooting.md#inspecting-the-effective-permissions)
shows what an app gets in the end, after the Flathub entry, your Nix options
and all override files.

### Permission syntax

`permissions` accepts the context options of `flatpak override`, each as
one string `--<option>=<value>`:

- `--share`, `--socket`, `--device`, `--allow`, their negations
  (`--unshare`, `--nosocket`, `--nodevice`, `--disallow`) and their `-if`
  forms (`--share-if`, `--socket-if`, `--device-if`, `--allow-if`).
- `--filesystem`, `--nofilesystem` and `--persist`. `xdg-download` and the other
  user directories need your `~/.config/user-dirs.dirs`
  ([Saved files are gone](troubleshooting.md#saved-files-are-gone)).
- `--env` and `--unset-env`.
- `--own-name`, `--talk-name` and `--no-talk-name`, plus the `--system-*`
  and `--a11y-own-name` forms.
- `--add-policy` and `--remove-policy`.
- `--usb`, `--nousb` and `--usb-list`, in Flatpak's list syntax: queries
  separated by `;`, with `!` for a hidden one, on one or more lines.
- `--no-desktop`. Flatpak ignores it, and so does flatnix.

`--env-fd` and `--usb-list-file` are refused. An fd number means nothing in
a Nix option, so use `--env`. Instead of a list file, write
`"--usb-list=${builtins.readFile ./usb-devices}"`.

flatnix rejects the following when the configuration is evaluated or
built:

- any other option
- an unknown filesystem mode suffix such as `:rwx` or `:RO`. Only `:ro`,
  `:rw` and `:create` are valid.
- an unknown condition in `--share-if`, `--socket-if`, `--device-if` or
  `--allow-if`. Flatpak accepts it, and the grant then never applies.
- a path that would expose flatnix's or Flatpak's bookkeeping
- names that `/.flatpak-info` can't hold as written. Flatpak accepts them
  and leaves them out of that file.
  - For `--env` and `--unset-env`, this is an empty name or one with a control
    character, `[`, a leading `#` or a space at either end.
  - For `--add-policy` and `--remove-policy`, this is a key whose subsystem
    or key is not a valid key-file name.

### `flatpak override` and Flatseal files

Restrictions you made with `flatpak override` or Flatseal also apply to the
flatnix app with the same ID at launch. So do global ones. Grants in those
files don't apply, because an app that can write the file may have made
them. Each launch names them in one warning, and
`flatnix info <appId> --show-permissions` lists them after the permissions.
Put the grants you want in `apps.<name>.permissions`.

If GLib can't parse such a file or finds an invalid value, the launch stops
with exit status 125 and names the file and line. `flatpak run` does the same.
Starting without the file could drop a restriction such as `!network`. flatnix
also stops when the file exists but can't be read, where Flatpak would ignore
it. Fix the file, or remove it with the command in the message. For your own
file it is `flatpak override --user --reset <appId>`. [architecture.md
§6.11](architecture.md#611-hardening-beyond-flatpak-all-) describes the
trade-off.

### Extra binds

`extraBinds` refuses destinations and sources that would break the
sandbox. Examples are `/`, `/proc`, `/run/flatpak`, `/run/systemd`,
`/nix/var`, `~/.var` and the bus, Wayland, `at-spi` and `doc` sockets in the
runtime directory. It refuses the sources `/`, `/run` and `/run/user` at any
destination. They hold the runtime directory's `.flatpak` and `.dbus-proxy`
directories, which a bind does not mask. Use `--filesystem=host`, which
masks them, or bind the directories the app needs.

A bind of a directory above `~/.local/share/flatpak`, such as
`~/.local/share`, shows that directory empty. It holds the portal permissions
of all apps. If an app such as a Flatpak front end needs it, bind
`~/.local/share/flatpak` itself and list it after the bind of the directory
above it. If the directory is a symbolic link, a read-write bind above it is
refused. Use a bind mount instead of the link. Filesystem grants follow the same
rule
([security-tradeoffs.md 6.12](security-tradeoffs/06-host-exposure.md#612-flatpaks-directory-is-hidden-below-broader-grants)).

A bind can also replace a file that every sandbox has, such as
`/etc/machine-id`. The helper sandboxes that browsers and Electron apps start
get neither your binds nor the file you replaced
([spawn.md 5.4](spawn.md#54-narrowing-invariant-i9)).

### Confirming an app ID

flatnix takes an app's Flathub identity from what the package says about
itself, and the app's Flathub permissions with it. It counts four signals:

- `id`: the package ships the app's desktop or metainfo ID.
- `program`: one of its programs is named like the app's command.
- `pname`: its Nix package name is the app's, directly or through the
  curated alias table.
- `homepage`: its `meta.homepage` is the one Flathub lists.

Two signals match the app. Three *confirm* it, and so does an
`apps.<name>.appId` you set. An unconfirmed match keeps Flathub's
permissions without the broad ones. Those are `home`, `host`, `host-os`,
`host-root`, `host-etc`, the whole `xdg-config`, `xdg-data`, `~/.config`,
`~/.local` and `~/.local/share`, in any mode. `--device=all` becomes
`--device=dri`. The report then says, for example:

```text
CHECK: app ID org.example.Editor not confirmed (desktop-id match, signals: id, homepage, but 3
  needed): broad grants withheld: --filesystem=home. If this package is org.example.Editor,
  confirm it with security.flatnix.apps.example-editor.appId = "org.example.Editor";
  (docs/security-tradeoffs.md 4.11)
```

Check the package's source and homepage. If it is the app, set that line.
All signals come from the package, so a package written to pose as an app
can still collect three. By confirming, you state that it is the app.
`acknowledgedBroadGrants` does not confirm an ID. If you don't want the
broad grants anyway, leave the ID unconfirmed and add the directories the
app needs with `apps.<name>.permissions`. See
[security-tradeoffs.md 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it).

### One package per app ID

As in a Flatpak installation, one app ID belongs to one installed package.
The app ID names the app's data directory (`~/.var/app/<appId>`), its
portal permissions, its desktop file and its sandbox profile.

Two packages with one ID fail the evaluation if you set the ID with
`apps.<name>.appId`. They fail the build if flatnix found the ID itself. The
message names both packages and the line to add. flatnix checks each of these
lists:

- `environment.systemPackages`
- one user's packages: `users.users.<name>.packages` and that user's Home
  Manager `home.packages`
- `home.packages` of a standalone Home Manager

The system's list and a user's list may each hold the app, as Flatpak allows
a system and a per-user installation. Launcher entries that start an
installed app under its identity, packages left unsandboxed and CLI
sandboxes don't count.

One app installed twice also fails the evaluation, for example
`programs.firefox.enable = true` with `pkgs.firefox` in the list too. The
message names the option that installs one of the builds. Remove the package
from the list
([Two packages with one app ID](troubleshooting.md#two-packages-with-one-app-id)).

Give a second build its own ID:

```nix
security.flatnix.apps.example-editor-nightly = {
  appId = "org.example.Editor.nightly";
  # not a Flathub ID: the strict profile, plus what the app needs
  permissions = [ "--share=network" "--filesystem=xdg-documents" ];
};
```

It then keeps its data in `~/.var/app/org.example.Editor.nightly`.

Some packages share one package name (`lib.getName`), such as nixpkgs'
`firefox` and `firefox-esr`. `apps.<name>` can't tell them apart. Install
one under its own name, `(pkgs.firefox-esr // { pname = "firefox-esr"; })`,
and use that name. See
[Two packages with one app ID](troubleshooting.md#two-packages-with-one-app-id)
and [security-tradeoffs.md 4.19](security-tradeoffs/04-identity-permissions-and-data.md#419-one-package-per-app-id).

### Narrowing broad grants

About a quarter of Flathub's apps have a broad filesystem grant: `home`,
`host`, `host-os`, `host-root`, or the whole `xdg-config`, `xdg-data` or
`~/.local`. flatnix applies them as Flatpak does when the app's ID is
confirmed ([Confirming an app ID](#confirming-an-app-id)).

An app with a writable broad grant can run code outside the sandbox. With
`home`, `host` or `host-root` it can change your shell start-up files and the
scripts on your `PATH`. With the whole `xdg-config`, `xdg-data` or `~/.local`
it can add autostart entries, systemd user units, `.desktop` files and programs
in `~/.local/bin`. See [Sharing data with unsandboxed
programs](#sharing-data-with-unsandboxed-programs).

The report lists the grants under `broadGrants` and marks each app with one
of these lines:

- `CHECK: not meaningfully sandboxed: <grants> reach ...` for `host` and
  `host-root`, also when read-only
  ([security-tradeoffs.md 6.2](security-tradeoffs/06-host-exposure.md#62-filesystemshost-and-host-root))
- `NOTE: write access to your home (<grants>) ...` for a writable `home`,
  `xdg-config`, `xdg-data`, `~/.config`, `~/.local` or `~/.local/share`
- `NOTE: broad Flathub filesystem grant: <grants>` for the others

To narrow an app, revoke each grant that its line lists, by name, then add
back the directories the app needs:

```nix
# the line says: home
security.flatnix.apps.someapp.permissions = [
  "--nofilesystem=home"
  "--filesystem=xdg-documents"
];
```

Each grant is revoked on its own. `--nofilesystem=host` removes a `host`
grant and leaves a separate `home` grant in place. Use the name the line
gives. `xdg-config` and `~/.config` are the same directory but separate
grants, as in Flatpak, so `--nofilesystem=~/.config` leaves an `xdg-config`
grant in place. `--nofilesystem=host:reset` revokes every filesystem grant
of the Flathub entry, also the narrow ones. Add back everything the app
needs and check the report afterwards.

To decide on every broad grant yourself, set
`security.flatnix.broadGrantsCheck = "error"`. The build then fails for each
app that keeps a broad Flathub grant you haven't listed in
`apps.<name>.acknowledgedBroadGrants`. The check runs after the builder has
found the app ID, so it also covers apps whose ID comes from their metainfo
or desktop file. The error names the package, the app ID and the grant. It
gives both ways out:

```nix
# narrow it
security.flatnix.apps.someapp.permissions = [ "--nofilesystem=home" ];
# or accept it
security.flatnix.apps.someapp.acknowledgedBroadGrants = [ "home" ];
```

`"home"` accepts the grant in any mode. `"home:ro"` accepts only the
read-only grant, so an update that makes it writable fails the build again.
Name the grant as the report's line does. `"~/.config"` does not accept an
`xdg-config` grant. Grants you add with `permissions` are not checked, and
an app that is not wrapped never fails. Without the option, the build goes
through when a database update adds a broad grant to an app you use.

The error lists every unacknowledged grant of one app. A package with
several apps stops at the first of them, so fix that one and rebuild to see
the next. To see every failing package at once, build
`system.build.flatnixReport` (Home Manager: `home.flatnixReport`). It shows
each one as `error` with the same message and keeps the `NOTE` and `CHECK`
lines of its apps. See
[security-tradeoffs.md 4.2](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants).

#### Narrowing by rule: `strictness = "narrowed"`

flatnix can narrow the broad grants of every app, or of chosen apps, by a
fixed set of rules. This is off by default.

```nix
security.flatnix.strictness = "narrowed";                  # every app
security.flatnix.apps.gimp.strictness = "narrowed";        # one app
security.flatnix.apps.someapp.strictness = "flathub";      # keep one app as Flathub has it
```

The rules are in `lib/data/narrowing.json`. They depend on the grant, never
on the app:

| Flathub grant | Under `"narrowed"` |
|---|---|
| `home`, `host`, `host-root` | `xdg-documents` and `xdg-download`, in the grant's own mode. A read-only grant stays read-only. Every other file goes through the file chooser and the document portal. |
| `host-os`, the whole `xdg-config`, `xdg-data`, `~/.config`, `~/.local`, `~/.local/share` | Kept. There is no rule yet. |

A rule applies only when the app can use the FileChooser portal. flatnix
looks for the portal's client code in the app's programs and the libraries
and plugins they load: GTK 3 and 4, Qt's portal platform theme, Chromium or
Electron. Python and JavaScript GTK apps count too. For them the search
follows the GObject introspection typelibs on the wrapper's
`GI_TYPELIB_PATH` to GTK. Without that signal the app keeps its grant.

Grants you add with `permissions` or list in `acknowledgedBroadGrants` are
never narrowed. If your `permissions` grant or revoke the same key
(`--nofilesystem=home`), the rule leaves it alone and adds no directories.
`broadGrantsCheck` treats a narrowed grant as resolved.

The rules do little for an app that also keeps a writable `xdg-config` or
`~/.config`. It can point `xdg-documents` and `xdg-download` elsewhere
through `user-dirs.dirs`.

The report marks each narrowed grant. It also marks each broad grant that
stays and says why:

```text
NOTE: narrowed: host -> xdg-documents xdg-download, FileChooser portal (strictness = narrowed, evidence: ...)
NOTE: not narrowed: xdg-config (no rule in lib/data/narrowing.json)
```

An app that opens files by path on its own loses the files it could reach
before. Examples are a photo or music library that scans folders, an editor
that opens a folder by path and a recent-files list. Give such an app the
folders it needs with `permissions`, or set its `strictness = "flathub"`.
The app matrix can run with the rules
([app-matrix.md 9](app-matrix.md#9-local-use)). See
[security-tradeoffs.md 4.14](security-tradeoffs/04-identity-permissions-and-data.md#414-narrowed-broad-grants-strictness--narrowed).

### Where a permission comes from

`flatnix permissions <appId>` lists an app's permissions as finish-args,
one per line, and shows where each one comes from. Like `flatnix info` and
`flatnix cves`, it also takes the package or program name of an installed
app (`flatnix permissions gnome-text-editor`). For a name it doesn't know,
it suggests the closest app ID:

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

A permission can come from these sources:

- the app's Flathub entry
- flatnix's strict base, for apps without a Flathub entry
- the curated overrides in `lib/data/nix-overrides.json`
  (`flatnix overrides`)
- layers flatnix generates: the X11 policy, the Electron and Chromium
  settings, the FHS mode and
  [narrowing by rule](#narrowing-by-rule-strictness--narrowed)
- your `apps.<name>` entries
- an override file read at launch
  ([`flatpak override` and Flatseal files](#flatpak-override-and-flatseal-files))

When several layers set a permission, the list shows the last one, because
that one decides. A grant that your entry repeats from an earlier layer is
shown as yours. Deleting it from your list leaves the earlier layer's grant
in place, so `--nix` offers no line to revoke it. To take it away, write its
revoking finish-arg, such as `--nofilesystem=home` for `--filesystem=home`.
The list is what a launch applies. Grants that an override file takes away
are listed below it.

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

Your current entries come first. After them, commented out, is a line for
each other grant that would revoke it. Uncomment the lines you want, add the
directories the app needs, replace the option in your configuration and
rebuild. The command only prints and changes nothing. Some entries have no
line because no finish-arg takes them back: `--persist`, `extraBinds` and
restrictions.

The sources are recorded at build time, and only with

```nix
security.flatnix.permissionOrigins = true;
```

The record is part of each app's profile. The launcher never reads it.
Turning the option on or off rebuilds every wrapper.

Without the option, `flatnix permissions` still lists the permissions and
their revoking lines. An app with a single layer, its Flathub entry or the
strict base, is still shown with that source. The others show `?`. `--nix`
can't show your current entries then, so keep them when you paste. It also
names the option by the package name. If your entries for the app sit under
its app ID, merge the lines into that entry instead of adding a second one.
See
[security-tradeoffs.md 4.15](security-tradeoffs/04-identity-permissions-and-data.md#415-the-permissions-viewer-prints-nix-it-changes-nothing).

### Ephemeral runs

An ephemeral run starts the app with a fresh, empty data directory and deletes
it when the app exits. Use it to try an app or to open something without
leaving history or caches. You can also start from a clean configuration
without touching your real one.

The launcher, `flatnix-run`, is not on `PATH`. Take it from the app's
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

- The app sees `~/.var/app/<appId>` as usual, with its `data`, `config` and
  `cache` directories, `$XDG_DATA_HOME` and the others, and its `--persist`
  paths. The directory behind it is new for each instance. It lives in the
  instance's private directory under `$XDG_RUNTIME_DIR/.flatpak/`. The real
  `~/.var/app/<appId>` is neither shown nor created, and the data of an app
  that Flathub renamed is not migrated.
- What the app writes stays in memory, because the runtime directory must be
  a tmpfs. It is one on any system with systemd-logind. Otherwise the
  launcher refuses to start an ephemeral run.
- When the instance exits, the launcher deletes the directory. If the
  launcher is killed first, the next flatnix or Flatpak launch removes it.
  Logging out clears the runtime directory too.
- A Spawn relaunch of the app is a new instance. This is rare, but Steam
  does it. With `apps.<name>.ephemeral` it gets its own empty directory.
  After `flatnix-run --ephemeral` it is refused, since it would use the real
  data.

You can't start an ephemeral run while a normal instance of the same app
runs, or the other way round. Instances of one app share
`$XDG_RUNTIME_DIR/app/<appId>`, the app's `/tmp` and its D-Bus names. Most
desktop apps also hand a second launch over to the running instance, so the
"ephemeral" window would be the persistent one. Several ephemeral instances
may run at once, each with its own directory.

This check has two gaps. Two launches started at the same moment are not
checked against each other. The check also runs in `flatnix-run`, so it
misses launches that don't go through it. When an ephemeral instance owns
the app's D-Bus name, D-Bus activation from a desktop entry or another
program's `Activate`/`Open` call reaches that instance directly. What the
window then writes is not kept.

An ephemeral run keeps some things:

- Files the app opens through the file chooser or the document portal are
  your real files. So are the paths of its filesystem grants (`home`,
  `xdg-download` and the others). Changes to them stay.
- Permissions that portals store for the app ID stay, such as screenshots,
  background running and notifications.
- Secrets it saves through the Secret portal or a keyring stay.
- Anything it sends over the network is sent.

See
[security-tradeoffs.md 4.12](security-tradeoffs/04-identity-permissions-and-data.md#412-ephemeral-runs-keep-portal-documents-and-grants).

Host theming (`hostTheming`) works as in a normal run. The host's toolkit
configuration is mounted read-only over the ephemeral `config` directory.
Nothing is read from the real `~/.var/app/<appId>` for it.

The build report has a `NOTE: ephemeral` line under each app with
`apps.<name>.ephemeral`, and `flatnix info <appId> --show-permissions` ends
with an `# Ephemeral:` comment for it. A one-off `flatnix-run --ephemeral`
shows in neither, because it is not part of the app's profile.

The data counts against the runtime directory's size limit, by default
about a tenth of the RAM. A large cache can fill the runtime directory for
the whole session. `limits.memoryMax` ([Resource limits](#resource-limits))
limits it too, since memory in a tmpfs is charged to the app that wrote it.

### Notifications for refused D-Bus names

An app that the sandbox refuses a D-Bus name often fails quietly. A tray
icon doesn't appear, or a feature does nothing. With `notifyBlocked`,
flatnix tells you when that happens:

```nix
# every app
security.flatnix.notifyBlocked = true;
# or one app (null, the default, follows the global setting)
security.flatnix.apps.gnome-text-editor.notifyBlocked = true;
```

The session bus proxy then logs what it filters, and the launcher reads that
log while the app runs. It sends a desktop notification
(`org.freedesktop.Notifications` on your session bus) for two kinds of
refusal:

- The app asked to own a name it may not own (`RequestName`). The
  notification shows `"--own-name=<name>"`.
- The app called a name it may not even see. The notification shows
  `"--talk-name=<name>"`.

The notification shows the whole line to add, for example:

```nix
security.flatnix.apps."org.example.App".permissions = [ "--own-name=org.kde.StatusNotifierItem-2-2" ];
```

flatnix never adds the line for you. You add it to your configuration, and
the next build applies it. The line uses the app ID as the key, which always
matches. A key by app ID rebuilds every wrapper, so you may prefer to put
the permission under the package name
([Per-app overrides](#per-app-overrides)).

Some refusals give no notification, or one without a line:

- A refused call to a name the app can see gives no notification, because no
  single grant allows it. This covers the portal call rules and the narrowed
  grants of names on a desktop shell's connection.
- For names that run code or inject input on the host, the notification
  explains why it offers no line. These are the desktop shells,
  `org.freedesktop.systemd1` and `org.freedesktop.Flatpak`
  ([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
  The same goes for the portal names that `dynamicLauncher` and `spawn`
  withhold. It also goes for any request to own a portal's name, whatever
  those settings are, because the app could then stand in for the portal.
- CLI sandboxes (`cli.<name>`) never notify, even with the global option
  on. Neither does an app with `--socket=session-bus`, because its bus is
  not filtered.
- Each name is notified once per launch. A launch sends at most five
  notifications, and at most one every five seconds. Further refusals of
  that launch are dropped.
- Only the session bus is watched. While `FLATNIX_LOG_DBUS` is set, the
  proxy's log goes to the terminal and no notification is sent. The same
  holds for `FLATNIX_AUDIT=1`, where audit mode reads the log and reports at
  exit ([Audit mode](troubleshooting.md#audit-mode)).
- Other blocks are not reported yet: files the sandbox does not show, Spawn
  calls refused by `spawn = "none"` and launches refused by policy.

The app chooses which names it asks for, so a notification can suggest a
grant the app wants but doesn't need. Read the name before you add it. Take
care in three cases:

- Only add an `--own-name` line for a name that belongs to the app. Some names
  are held by a desktop service, such as `org.freedesktop.Notifications` or
  `org.freedesktop.secrets`. The app can take such a name over when the service
  restarts and answer other apps in its place. flatnix screens only portal
  names for this.
- Some calls only need to see a name, for example to ask who owns it. They
  get a `--talk-name` line, which grants more than the call needed. flatnix
  has no grant that only shows a name.
- When the pipe drops log lines, a refusal can be put down to the name of
  the message before it. The line then has the wrong name, or a grant the
  app already has. Check that the app doesn't already have it. See
  [security-tradeoffs.md, section 9](security-tradeoffs/09-smaller-trade-offs.md#9-smaller-trade-offs).

### Resource limits

`limits` caps what one app may use. It applies to the transient systemd
scope that flatnix starts each instance in
(`app-flatnix-<appId>-<instance>.scope`):

```nix
security.flatnix.apps.chromium.limits = {
  memoryMax = "4G";  # MemoryMax=: bytes, or a number with K, M, G or T
  cpuQuota = 200;    # CPUQuota=: percent of one CPU (200 = two CPUs)
  ioWeight = 50;     # IOWeight=: 1 to 10000, systemd's default is 100
  tasksMax = 1024;   # TasksMax=: processes and threads
};
```

There are no limits by default, and each field you leave out keeps systemd's
default.

- `memoryMax`: at the limit, the kernel reclaims the app's memory and then
  kills processes of the scope.
- `tasksMax`: at the limit, creating another process or thread fails.
- `cpuQuota`: throttles the scope to that share of CPU time.
- `ioWeight`: relative to other cgroups. It needs a disk scheduler that
  supports weights and the `io` controller delegated to your systemd manager.
  The default `user@.service` of systemd delegates only `cpu`, `memory` and
  `pids`. So on most systems `IOWeight` shows in `systemctl --user show` but
  does nothing. To delegate `io`, add a drop-in for `user@.service` with
  `Delegate=cpu cpuset io memory pids`.

The scope holds the app, the launcher and its D-Bus proxy. Each Spawn
sub-sandbox, such as the one a browser's renderers share under zypak, gets its
own scope with the same limits. The limits apply to each scope, not to their
sum. Services that the app starts through D-Bus or a portal run outside the
scope.

Limits need `systemdScope = true` (the default) and a systemd user session.
flatnix normally skips the scope for an app started from a systemd service
(D-Bus activation). An app with limits gets one there too. If the scope
can't be created, the app doesn't start.

Limits are not a security boundary. An app that can talk to the systemd user
manager could change them. This needs `org.freedesktop.systemd1` on the session
bus, a grant flatnix does not take from Flathub. The sandbox does not see
systemd's private socket.

The build report has a `NOTE: resource limits` line under each app with
limits. `flatnix info <appId> --show-permissions` lists them in a
`# Resource limits:` comment at the end. To check a running instance:

```sh
systemctl --user list-units 'app-flatnix-*'
systemctl --user show 'app-flatnix-<appId>-<instance>.scope' \
  -p MemoryMax -p CPUQuotaPerSecUSec -p IOWeight -p TasksMax
```

### Network control

An app with the network shares the host's network namespace, as under
Flatpak. It can reach every service on the host's loopback (`127.0.0.1`,
`::1`), every device on your LAN and the host's abstract Unix sockets
([security-tradeoffs.md 6.6](security-tradeoffs/06-host-exposure.md#66-apps-with-the-network-reach-services-on-the-hosts-loopback)).
`network` gives such an app its own network namespace.
[pasta](https://passt.top/) (passt), a user-mode network stack from nixpkgs,
connects it to the outside:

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
| `"no-lan"` | the internet, DNS through the host's resolver | the above, and `10/8`, `172.16/12`, `192.168/16`, `100.64/10`, `169.254/16`, `fc00::/7`, `fe80::/10`, `fec0::/10`, multicast, and every network the host's interfaces are on at launch, such as the global IPv6 `/64` of your home network or a public IPv4 subnet |

How it works:

- bubblewrap creates the namespace (`--unshare-net`) and waits. The
  launcher adds a packet filter and routing rules and starts pasta for it.
  The host's loopback is unmapped, and no ports are forwarded in either
  direction. Only then does the app start. If any step fails or the launcher
  dies, the sandbox is killed before the app starts. The launcher says why.
- pasta copies the host's address and routes into the namespace, so the app
  sees the same address as the host. Connections leave through ordinary
  sockets of the host, so the host's outbound firewall and VPN apply.
- The host's inbound firewall does not apply. A connection to one of the
  host's own addresses would arrive over the host's loopback. Both modes
  therefore refuse every address the host's interfaces have when the app
  starts. Addresses the host gets later are not covered until the app
  restarts
  ([6.5](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta)).
- The sandbox's `/etc/resolv.conf` names two link-local addresses, and pasta
  forwards port 53 on them to the host's first resolver. That also works when
  it listens on the host's loopback, as systemd-resolved and a local dnsmasq
  do. The host's `search`, `domain` and `options` lines are kept, so short
  names resolve as on the host.
- Port 53 on the two resolver addresses stays open in both modes. Their
  other ports are refused.
- `no-lan` also refuses the ranges above. It takes the host's own networks
  from the kernel's address list at launch. With IPv6, devices at home
  usually have public addresses in the router's `/64`, which no fixed range
  covers. Prefixes shorter than `/8` (IPv4) or `/32` (IPv6) are left out. A
  network the host joins later, such as a VPN, is not covered until the app
  restarts.
- Both modes refuse an address twice in the namespace. Routing rules usually
  give an ordinary socket `EACCES` (`Permission denied`) at once. They don't
  stop an IPv4 socket that names its interface, nor all multicast and
  broadcast. An nf_tables packet filter therefore drops the same
  destinations for every socket. A UDP send then fails with `EPERM`, and a
  TCP connect times out. The app has no capability in the namespace and
  can't remove either.
- Both modes need policy routing and nf_tables in the kernel, which common
  distribution kernels have. Without nf_tables an app with either mode does
  not start. That also happens when the kernel may not load the module, for
  example with `security.lockKernelModules` when nothing loads it at boot.
  In that case add `boot.kernelModules = [ "nf_tables" ]`.
- With IPv6 but no IPv6 policy routing, the app gets IPv4 only.
- Host services the app may use still reach the LAN on its behalf. Examples
  are printing, systemd-resolved and D-Bus names such as GVfs or Avahi. The
  option covers only the app's own sockets.
- No port the app listens on is reachable from the host or the LAN.
- pasta runs as your user, one process per instance, in the app's systemd
  scope with `systemdScope` on. It exits within about a second after the
  sandbox.

The option applies only when the app has the network. An app without it
already has its own namespace with only a loopback. If a runtime override
later grants the network, the option applies then. Spawn sub-sandboxes of
the app get no network, and a relaunch through Spawn gets its own private
namespace. CLI sandboxes have the same modes as `cli.<name>.networkMode`
([cli-sandbox.md §5.7](cli-sandbox.md#57-network)).

What stops working:

- Discovery on the LAN under both modes: mDNS, SSDP, network printers and
  casting. `no-lan` refuses multicast. Under `no-loopback` it leaves, but
  the answers don't come back through pasta.
- Logins that redirect your browser to `http://127.0.0.1:<port>` of the
  app. The browser outside can't reach that port.
- X11 or PulseAudio servers on TCP. The same goes for anything else on the
  host's loopback that the app should reach, such as a local proxy or model
  server.
- Under `no-lan`, everything on the LAN, such as a NAS, a local media or
  sync server and a router's web interface.

There are no allowlists of host names or per-port rules, and flatnix can't
route one app through a VPN or Tor. To send one app's traffic through a
proxy, set its proxy variables with `environment`, for example
`ALL_PROXY = "socks5h://proxy.example:1080"`. The proxy must not be on the
host's loopback. For a proxy there, keep the app on the host's namespace.

The trade-offs are in
[security-tradeoffs.md 6.5](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta).
To see what a launch would run, use `flatnix-run --profile <profile>
--print-bwrap-args=json -- true`. It lists pasta's arguments under
`network`.

### Audio: playback only

Most media players, browsers and games get the PulseAudio socket
(`sockets=pulseaudio`) from their Flathub entry. An app with it can play
sound. As under Flatpak, it can also record from every microphone, record
what other apps play and control their streams
([security-tradeoffs.md 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)).
`audio = "playback-only"` only lets the app play:

```nix
security.flatnix.apps = {
  # plays music, never needs the microphone
  somemusicplayer.audio = "playback-only";
  somegame.audio = "playback-only";
};
```

On NixOS this turns on `security.flatnix.audio.playbackOnlyServer`. That is
a second `pipewire-pulse` for every user, started on first use, with its
socket at `$XDG_RUNTIME_DIR/flatnix-pulse-playback/native`. The app gets
that socket at the usual place (`/run/flatpak/pulse/native`) instead of the
session's. The server plays into your session's PipeWire graph, so the sound
comes out of the same devices and shows up in your volume control. Every
client of this server is restricted, whatever it says about itself:

| The app can | The app cannot |
|---|---|
| play on any output device, through the PulseAudio protocol | record from any source, neither microphones nor the monitors of outputs (what other apps play) |
| list the output devices with their monitors, and other apps' playback streams with their properties | see microphones or capture streams, which are not listed |
| | change the volume or mute of a device or the default output, or mute, move or end another app's stream |
| | load modules, or claim to be a sound manager (`media.category=Manager`) |
| | open the sound cards directly. It gets no `/dev/snd`, also not with `devices=all` |

Grants of PipeWire's own socket (`xdg-run/pipewire-0`) from the app's
Flathub entry are withheld. `flatnix permissions <appId>` lists them with
the reason. A grant that would reach the session's sound server another way
is a build error that names it. Examples are `--filesystem=host`, `xdg-run`
itself and `xdg-run/pulse`. Remove the grant, or keep the full socket for
this app.

What it needs and what changes:

- It needs PipeWire with WirePlumber (`services.pipewire.enable`,
  `services.pipewire.wireplumber.enable`). Otherwise the build fails and
  says so. The original PulseAudio server is not supported.
- The NixOS module runs the server. If only Home Manager inside NixOS sets
  `audio`, set `security.flatnix.audio.playbackOnlyServer.enable = true` in
  the NixOS configuration. Without it Home Manager warns, and the app starts
  without sound. Standalone Home Manager can't run the server.
- If the server is off or failed, the app gets no sound at all, never the
  session's socket. The launcher warns.
- Apps that record lose the microphone. Keep apps for calls, recording,
  voice chat and browser meetings on the full socket.
- Apps that use ALSA directly, without the PulseAudio plugin, have no
  sound, since `/dev/snd` is withheld.
- All apps with `"playback-only"` share the one server. They see each
  other's playback streams, as they see every other app's, but can't change
  them.

Spawn sub-sandboxes of the app get the same treatment. CLI sandboxes don't
have this option. `null` or `"full"` (the default) keep the profile's sound
access as under Flatpak. The design and what it leaves open are in
[security-tradeoffs.md 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)
and [roadmap-v2.md §6.18](roadmap-v2.md#618-audio-isolation).

## Packages installed through other options

flatnix wraps the declarative package lists: `environment.systemPackages`,
`users.users.<name>.packages`, Home Manager's `home.packages`, and on NixOS
`services.dbus.packages` and `systemd.packages`. It does not see packages
set through other options, such as `services.<x>.package`. They run
unsandboxed. Many `programs.<x>` modules add their package to
`environment.systemPackages`, which is wrapped. If they also use the
package's store path in a unit, a generated script or a configuration file,
that use is not. Wrap such packages yourself. In Home Manager, which has
`services.flameshot`:

```nix
services.flameshot.package = config.security.flatnix.wrapPackage pkgs.flameshot;
```

In NixOS, for a unit that starts an app:

```nix
systemd.user.services.myapp.serviceConfig.ExecStart =
  "${config.security.flatnix.wrapPackage pkgs.myapp}/bin/myapp";
```

A wrapper can be a module's `package`. Modules such as `programs.firefox`,
`programs.thunderbird` and `programs.vesktop` call `package.override` or
`package.overrideAttrs` to apply their settings. On a wrapper these override
the original package and wrap the result again with the same settings. The
module's settings, such as Firefox policies, reach the app, and the result
is still sandboxed.

Functions of a package that make a variant of it also return a wrapper.
Examples are `withPackages` and the `withAddons` that Home Manager's
`programs.anki` uses. A variant with another name (`anki-with-addons`) keeps
the settings of the original's name (`apps.anki`). Evaluation knows it as
this configuration's own wrapper. Some of these modules also put the package
into the package lists, where it is already wrapped:

```nix
programs.firefox = {
  enable = true;
  package = config.security.flatnix.wrapPackage pkgs.firefox;
  policies.DisableTelemetry = true;
};
```

A wrapper made by the NixOS module keeps the system's settings when you put
it in Home Manager's `home.packages`
(`osConfig.security.flatnix.wrapPackage pkgs.foo`). Home Manager does not
warn about it or wrap it again. For the user's settings, use Home Manager's
own `config.security.flatnix.wrapPackage`. The other way round works too. A
wrapper from a user's Home Manager module
(`config.home-manager.users.<name>.security.flatnix.wrapPackage pkgs.foo`)
in `environment.systemPackages` keeps that user's settings for every user of
the system.

### Raw store paths

Starting a program by its store path bypasses the wrapper. Examples are a
systemd service with `ExecStart=${pkgs.foo}/bin/foo` and a compositor key
binding `exec ${pkgs.foo}/bin/foo`. An autostart entry that points into the
unwrapped package and a session variable such as `BROWSER` do the same. Use
`config.security.flatnix.wrapPackage pkgs.foo` in such places:

```nix
xdg.configFile."sway/config".text = ''
  bindsym $mod+b exec ${config.security.flatnix.wrapPackage pkgs.firefox}/bin/firefox
'';
```

flatnix warns about the cases it can see at evaluation time. It checks enabled
user units, `environment.etc` and `home.file` entries (`xdg.configFile`
included), the session variables and the X session commands. Outside unit
`ExecStart`s and autostart entries, only a path into the package's `bin`,
`sbin` or `libexec` counts. An icon or a wallpaper does not warn. The warning
names packages that are installed sandboxed. It also names graphical apps from
the curated alias table that are installed nowhere. To keep a program
unsandboxed on purpose, list it in `exclude`. [security-tradeoffs.md
5.5](security-tradeoffs/05-what-stays-unsandboxed.md#55-imperative-installs-and-raw-store-paths-bypass-flatnix)
has the full list.

### Imperative installs

Apps installed or started with `nix profile install`, `nix-env -i`,
`nix run` or `nix shell` run unsandboxed. A copy in a profile that comes
first wins over the wrapped one. This holds on `PATH` and for desktop
entries and D-Bus services in `XDG_DATA_DIRS`. Install GUI apps through the
package lists, or wrap them with `config.security.flatnix.wrapPackage`.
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
default. Turn it on with

```nix
security.flatnix.imperativeRun.enable = true;
```

Then try an app without installing it:

```console
$ flatnix run nixpkgs#gnome-text-editor
$ flatnix run .#my-app -- --some-argument
$ flatnix run --app-id org.gnome.TextEditor nixpkgs#gnome-text-editor
```

It builds the flake's package with the builder and the global settings of your
configuration. These include the X11 policy, Landlock, `hardening.*`,
`strictness`, Spawn's default access, `chromiumSandbox` and host theming. Then it
starts the program that `nix run` would start inside the sandbox. That is
`meta.mainProgram`, or the package name without it. Arguments after `--` go to the program.

What the run gets:

- **The strict profile.** No `apps.<name>` entry applies. Every program of
  the package is sandboxed, also one that the built-in excludes or the
  desktop-component detection would leave alone. If the wrapper still does
  not sandbox the program, `flatnix run` refuses to run it. An example is a
  `buildFHSEnv` package with `fhs.enable = false`.
- **The app ID `org.flatnix.run.<pname>`.** A flake from anywhere can ship any
  desktop file or metainfo. So the run never takes a Flathub entry or an app ID
  from the package's files. Its data is in
  `~/.var/app/org.flatnix.run.<pname>`, apart from an installed copy of the
  same app.
- **`--app-id <id>`** gives the run that app ID, as `apps.<name>.appId`
  does for an installed app. With a Flathub entry for the ID, the run gets
  that entry's permissions and shares the app's data in
  `~/.var/app/<id>`. Use it only for a package you trust to be that app.

Only flake installables work: a flake reference with an optional attribute
path (`nixpkgs#hello`, `.#app`, `github:owner/repo#pkg`, `/path/to/flake`,
`path:./dir`). The attribute path is looked up under `packages.<system>` and
`legacyPackages.<system>`. Without one, flatnix takes
`packages.<system>.default` or `defaultPackage.<system>`. Flake `apps`
outputs, raw store paths, Nix files and `^output` selections are refused.

`--print-wrapper` builds and checks the wrapper and prints the program's
path instead of running it. As with `nix run`, the wrapper is not kept as a
garbage-collection root.

The configuration installs a small Nix file, `/etc/flatnix/wrap.nix`, or
`$XDG_DATA_HOME/flatnix/wrap.nix` with standalone Home Manager. The
`flatnix` command's configuration names the file's store path, and the
command evaluates only that path, never the link. The file refers to the
nixpkgs source your configuration is built with, so the system closure grows
by a few hundred MB. Nix may keep that source anyway, for example for the
flake registry. The sandbox's tools (`bwrap`, `xdg-dbus-proxy`, the shell and
core utilities inside the sandbox) are the same store paths your installed
wrappers use. With Home Manager inside NixOS the NixOS setting decides.

**Evaluation is pure, but not sandboxed.** Only the program itself runs
sandboxed. Run only flakes whose Nix code you would also give to `nix run`,
and check their `inputs` for local paths.

- `flatnix run` evaluates the flake output with `nix eval` in Nix's pure
  mode, as `nix run` does. It writes no lock file into a local flake.
- Pure mode stops the flake's Nix code from reading your environment variables
  or a file by its absolute path. Overlays and a `config.nix` for nixpkgs in
  your home directory, or one named by `NIXPKGS_CONFIG` or `NIX_PATH`, are not
  read.
- Pure mode does not keep your files from the flake. A flake can name any
  file or directory you can read as an input, with a `path:`, `git+file:` or
  `tarball+file:` URL such as `path:/home/<you>/.ssh`. Nix copies the input
  into the Nix store, which every local user can read. The flake's code can
  read it there and send it out, for example through a fixed-output
  derivation. `nix run` behaves the same way.
- The flake's code runs with your user's rights inside the evaluator. It can
  fetch from the network. Through import-from-derivation it can also build
  and run builders in Nix's build sandbox.

[security-tradeoffs.md 5.7](security-tradeoffs/05-what-stays-unsandboxed.md#57-flatnix-run-sandboxes-the-program-not-the-evaluation)
has the details.

**`broadGrantsCheck = "error"`.** No `apps.<name>.acknowledgedBroadGrants`
applies to a run. With the check on, `flatnix run --app-id <id>` fails to
build when the Flathub entry for `<id>` has a broad filesystem grant.
Install such an app through your configuration and acknowledge the grant
there.

#### An optional shell alias

flatnix does not change `nix run` for you. If you want `nix run` to use
`flatnix run` in your interactive shell, define this in bash or zsh:

```sh
nix() {
  if [ "$1" = run ]; then shift; command flatnix run "$@"; else command nix "$@"; fi
}
```

This is not a security boundary. `command nix run`, scripts, non-interactive
shells, other shells, `nix shell`, `nix profile install` and every program
that starts `nix` itself bypass it and run the program unsandboxed. The
function also sends command-line tools through `flatnix run`, where they
have no access to your files. Call `command nix run` for those.
`flatnix run` takes none of `nix run`'s options. `flatnix check` still finds
what imperative installs put first on `PATH`.

### Built-in excludes

Some packages are left unsandboxed by default (`lib/data/excludes.json`). These
are terminal emulators, desktop shells, file managers, editors and IDEs, admin
tools and FHS game launchers such as Lutris, Heroic, Bottles and steam-run.
Steam is not excluded. flatnix warns about installed editors, game launchers
and admin tools that this list excludes. List such a package in `exclude` to
acknowledge the warning, or in `extraPackagesToWrap` to sandbox it anyway.

### Packages that opt themselves out

A package with `passthru.flatnixSkip = true` is not wrapped. The package
decides this, not your configuration. flatnix therefore warns about every
installed package that sets it, except its own helper packages, and the
report marks it `CHECK`. List it in `exclude` to acknowledge the warning, or
in `extraPackagesToWrap` to sandbox it. The same holds for a package that
says it is a flatnix wrapper (`flatnixWrapped`) that your configuration did
not make. The report marks every package that the build passes through as
such a wrapper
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
  flag) can do less than its caller. It has no home, no app data and no
  D-Bus. It gets only the display, sound and devices that the caller has and
  asks for. An app needs `apps.<name>.spawn = "sandbox"` or `"all"`. Apps
  in zypak mode get `sandbox` automatically.
- A *relaunch* (Spawn without `SANDBOX`) starts the same app with the same
  permissions, optionally with its own `/usr`. Steam's pressure-vessel uses
  this. An app needs `apps.<name>.spawn = "all"`.

The default access is `none`, set by `spawn.defaultAccess`. Flatpak allows
both kinds to every app. It has no permission for Spawn, so an app's
metadata can't say whether the app needs it. In flatnix you decide per app.

An app with `none` can't call Spawn at all. The D-Bus proxy answers with
`org.freedesktop.DBus.Error.AccessDenied`. If you see that error in an app's
output, the app needs `apps.<name>.spawn`. Some apps report it in their own
words. Steam stops at its first start with a dialog that it needs a working
flatpak-portal service. An app with `sandbox` that asks for a relaunch gets
exit status 125 and an error that names `spawn = "all"`.

Evaluation warns about every sandboxed multi-arch FHS environment, such as
Steam, whose access is `none` only because nothing set another. Any
`apps.<name>.spawn` value silences that warning, also `"none"`.

The report marks every app with `apps.<name>.spawn = "all"` with a `NOTE`.
Apps that combine Spawn with `allowUserNamespaces` get a `CHECK`, because
their requests that join the app's pid namespace are refused.
`spawn.defaultAccess = "all"` gives an evaluation warning, and the report's
Spawn line names any default access other than `none`
([security-tradeoffs.md §3.3](security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam)).

### Next to a real Flatpak

There can be only one owner of the bus name `org.freedesktop.portal.Flatpak`
per session. With `services.flatpak.enable`, the system's flatpak-portal owns
it and flatnix gives way. So adding Flatpak to a working configuration does not
break its build or activation. Spawn for flatnix apps is then off, with a
warning. flatnix's own service is not installed and Flatpak is untouched.
Standalone Home Manager does the same when activation finds a host Flatpak's
portal. Activation prints the warning and succeeds.

Spawn calls of flatnix apps then fail. Apps that don't use Spawn and real
Flatpak apps are unaffected. The report says
`Spawn (apps starting sandboxed helper processes): off (Flatpak enabled, see warning)`
and marks the apps that ask for Spawn.

You have two choices:

- `spawn.interceptFlatpakPortal = true` gets Spawn anyway. The system's
  flatpak-portal then starts `flatnix-spawn`, which passes real Flatpak
  apps' Spawn calls to the real `flatpak` unchanged. It is opt-in because
  those calls then go through `flatnix-spawn`.
- `spawn.enable = false` silences the warning.

`spawn.enable = true` next to Flatpak without the interception is an
evaluation error. In standalone Home Manager it is an activation error.

A package can bring its own `org.freedesktop.portal.Flatpak` service without
`services.flatpak.enable`, for example `flatpak` in
`environment.systemPackages` or in a user's packages. The NixOS build then
fails and lists the choices.

[Security trade-offs 3.2 and 3.3](security-tradeoffs/03-portals-and-process-creation.md#32-spawn-on-by-default-and-what-happens-next-to-flatpak)
describe the risks, and [`spawn.md`](spawn.md) §2.2 the wiring.

### After changing the Spawn configuration

After a switch that changes the Spawn configuration, restart the portal:

```sh
systemctl --user restart flatnix-flatpak-portal
```

On NixOS with `interceptFlatpakPortal` the unit is `flatpak-portal`.
Standalone Home Manager always uses `flatnix-flatpak-portal`. You can also
wait until the portal exits by itself.

## Home Manager

Inside NixOS you don't need to do anything. When Home Manager's NixOS module
is imported, flatnix adds its Home Manager module to
`home-manager.sharedModules`. It inherits the NixOS settings.

### Standalone Home Manager

Import the module in your Home Manager configuration, or start from the
template, `nix flake init -t github:WitteShadovv/flatnix#home-manager`:

```nix
homeConfigurations.me = home-manager.lib.homeManagerConfiguration {
  modules = [ flatnix.homeManagerModules.default { security.flatnix.enable = true; } ];
  # ...
};
```

On another distribution, check the host requirements first. flatnix needs an
xdg-desktop-portal
([FAQ](faq.md#does-it-work-with-home-manager-on-another-distribution)) and
unprivileged user namespaces. Ubuntu 23.10 and later restrict those.
[Trade-off 1.4](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)
compares the two ways to allow them.

Standalone Home Manager has no `/etc/flatnix/host.json`. The launcher then
computes host closures (GPU drivers, fonts) with `nix-store -qR` the first
time and caches them in `$XDG_RUNTIME_DIR/.flatnix/cache`.

Standalone Home Manager cannot see whether the system runs
xdg-desktop-portal. The launcher warns at start-up when the document portal
is missing.

### The `home-manager` flake input

Only flatnix's own `checks` use its flake input `home-manager`. Nix never
downloads it for a configuration that uses flatnix. If your flake has a
`home-manager` input, add
`inputs.flatnix.inputs.home-manager.follows = "home-manager";` so that your
`flake.lock` has one Home Manager. Without one, `follows = "";` keeps the
entry out of your `flake.lock`.

## Without flakes

flatnix is documented and tested as a flake. The NixOS module is a plain
file, `modules/nixos.nix`, that needs no flake inputs. You can import it
from a fetched copy of the repository:

```nix
# configuration.nix
let
  flatnix = fetchTarball {
    # use the latest release
    url = "https://github.com/WitteShadovv/flatnix/archive/v0.4.2.tar.gz";
    # sha256 = "...";  # pin it: Nix prints the hash on the first build
  };
in
{
  imports = [ "${flatnix}/modules/nixos.nix" ];
  security.flatnix.enable = true;
}
```

niv and npins work the same way. Import `modules/nixos.nix` from the fetched
source. CI does not test this. Evaluation of such a configuration was
checked by hand. The library (`lib/`) and the Home Manager module
(`modules/home-manager.nix`) are plain files as well, but nobody has tried
them without flakes.

## Binary cache

CI pushes flatnix's own build outputs to a public Cachix cache: the
launcher, the seccomp filters, zypak and the wrapper builder. You don't have
to compile them yourself if your nixpkgs matches:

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

Nix accepts a substituter from the command line only for root and for users
in `nix.settings.trusted-users`. Other users get a warning and the
`--option` lines are ignored, for example with `nixos-rebuild build-vm`
without `sudo`.

### When the cache hits

The modules build the launcher, the seccomp filters and zypak from your
system's `pkgs`. A store path is in the cache only if CI built it from
the same nixpkgs revision. With `inputs.nixpkgs.follows = "nixpkgs"`, as in
the quick start, that is the revision in your own lock. CI builds three
(`.github/workflows/ci.yml`, `scripts/ci-build`) and pull requests do not push
to the cache:

- **The head of nixos-unstable**, in the daily run. The cache hits if your lock
  points at the commit that a daily run built.
- **The flake's own `flake.lock`** (nixos-unstable), on every push to `main`
  and in manual runs on `main` or `development`. It is updated about once a
  month (`.github/dependabot.yml`), so it is usually older than the
  nixos-unstable you update to.
- **The head of the NixOS release CI tests**, currently nixos-26.11 ([Platforms
  and NixOS releases](compatibility.md#platforms-and-nixos-releases)). Each
  run, including the daily one, resolves it at the start. The cache hits if
  your lock points at the same commit of that release branch. The branch moves
  a few times a week. A lock that is a day or two old often matches, and an
  older one often does not.

What does not hit is built locally on the first rebuild:

- the launcher, `flatnix-run` with its sibling programs (Rust). This is the
  largest part and takes a few minutes on a typical desktop.
- zypak (C++) and the seccomp filter generator (C, with libseccomp). These
  are shorter.
- the Flathub database, `flatnix-migrate` and the wrapper builder. They copy
  files or are Python scripts and need no compiler.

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

The flake declares no `nixConfig`. Nix would ask whether to trust it on
every `nix develop`, which hangs non-interactive callers such as direnv. Nix
also ignores substituters from a flake unless you are in `trusted-users`.

## Moving existing app data

A sandboxed app keeps its settings and data in `~/.var/app/<appId>`, as it
would under Flatpak:

| Variable | Directory |
|---|---|
| `$XDG_CONFIG_HOME` | `~/.var/app/<appId>/config` |
| `$XDG_DATA_HOME` | `~/.var/app/<appId>/data` |
| `$XDG_CACHE_HOME` | `~/.var/app/<appId>/cache` |
| `$XDG_STATE_HOME` | `~/.var/app/<appId>/.local/state` |

A Flathub Flatpak with the same app ID uses the same directory.

Every app starts empty the first time it runs sandboxed. What it wrote to
`~/.config/<x>` before is still there, but the app no longer sees it.
flatnix does not move or share that data by itself. `flatnix-migrate` is
installed with the module and copies the parts you choose:

```sh
flatnix-migrate --list                         # the installed flatnix apps
flatnix-migrate example ~/.config/example      # shows the plan, asks before copying
flatnix-migrate --yes example ~/.config/example ~/.local/share/example
```

`flatnix-migrate` knows nothing about particular apps. To find out which
paths an app uses, check its documentation or what it wrote before.

An app's ID can change through a flatnix or database update or a changed
`apps.<name>.appId`. Its data is then in the old ID's directory.
`flatnix-migrate --from-app-id <old ID> <app>` copies all of
`~/.var/app/<old ID>` into the app's directory, with the same plan, question
and rules as below. The old directory is left as it is
([updates.md 3.3](updates.md#33-when-an-apps-id-changes)).

### Choosing the app and the paths

Name the app by its app ID, its package name or one of its program names.
`flatnix-migrate` looks it up in the app index of your configuration. On NixOS
that is `/etc/flatnix/apps.json`, with a section per user. Standalone Home
Manager installs its own index and also reads that file. An index or a profile
that does not resolve into the Nix store is ignored. So a file planted in your
home directory can't redirect the copy.

An app of [deferred-apps](https://github.com/WitteShadovv/deferred-apps) in
recipe mode gets its sandbox at its first start. After that you can name it like
an installed app, and the same rules apply to its paths. Before that
`flatnix-migrate` copies nothing and asks you to start the app once. This is also
the case after an update or a garbage collection, until the next start makes the
sandbox again. The first start may write default settings, so you may need
`--force` to replace them.

`flatnix-migrate --list` shows such an app as `(not started yet)`, with the app ID
that flatnix expects from the configuration, or `-` if it knows none. The names
are in `/etc/flatnix/deferred-apps.json`, or in Home Manager's own list. Nix looks
up where the sandbox is. It only evaluates and starts no build and no download.

Each path goes where the app looks for it, below `~/.var/app/<appId>`:

| Host path | Destination |
|---|---|
| `$XDG_CONFIG_HOME/<x>` (`~/.config/<x>`) | `config/<x>` |
| `$XDG_DATA_HOME/<x>` (`~/.local/share/<x>`) | `data/<x>` |
| `$XDG_CACHE_HOME/<x>` | `cache/<x>` |
| `$XDG_STATE_HOME/<x>` | `.local/state/<x>` |

Another path in your home directory (`~/.<x>`) is accepted only if the
app's permissions persist it. `--persist=.<x>` keeps it in
`~/.var/app/<appId>/.<x>`, and `--persist=.` keeps every path. With
`--to <dir>` you choose the destination below `~/.var/app/<appId>`
yourself, for one path at a time.

`flatnix-migrate` refuses paths that the app does not read from its own
directory:

- a path covered by an `xdg-config/<x>`, `xdg-data`, `xdg-cache` or `~/<x>` grant.
  The grant binds the host's directory over the app's own.
- a persisted path of an app with `home` or `host` access. The app sees the
  host's file itself.

### How it copies

- **It copies.** The host copy is not changed, moved or bound into the
  sandbox. Later changes on either side stay on that side.
- **It asks.** It prints the plan: what goes where, the number of files,
  directories and links, the size, and existing files. It copies only after
  you answer `y` on a terminal, or with `--yes`. Without a terminal, or
  with `--dry-run`, nothing is copied.
- **It keeps existing files.** The app may have written its own defaults on
  its first start. Files that exist in the app's directory are replaced only
  with `--force`. Without it, one existing file means that nothing is
  copied. Directories are merged. The check happens before copying.
- **It stops if it cannot read something.** The plan marks such files and
  directories as `UNREADABLE`, and nothing is copied.
- **It does not roll back.** The copy can fail part way, because the disk is
  full or the app writes at the same time. The message then names the file.
  That file is removed, and what was copied before it stays. Run the command
  again with `--force`.
- **It copies symbolic links as links**, with the same target, and never
  follows them. A link can point outside what is copied, for example an
  absolute path, `../..` or a dotfile manager's link. The sandbox usually does
  not contain its target. The plan lists each one. To copy what such a link
  points to, name the target and choose the destination with `--to`.

`~/.var` and `~/.var/app` can be links, for example to another disk. The copy
goes where they lead, as when the app starts. The app can write its own
directory, so `flatnix-migrate` opens nothing there through a symbolic link. A
link at `~/.var/app/<appId>` or at its `config`, `data`, `cache` or
`.local/state` directory is refused. Without `--force` a link anywhere in the
destination is refused. With `--force` a link inside the copied tree is
replaced by a directory or a file, never written through.

### Before you copy

- Close the app first. Copying under a running app can mix old and new
  files.
- Copy from host locations. A source that a sandboxed app can write, such as
  another app's directory named with `--to`, holds what that app put there.
  The source's directories are resolved when the plan is made and opened
  without following links when copying. If one became a symbolic link in
  between, the copy stops.
- The permissions are those of the installed profile. Grants added only at
  launch (`runtimeOverrides`) are not seen. Such a path may be copied
  although the app reads the host's own.

## Sharing data with unsandboxed programs

A writable filesystem grant lets the sandboxed app change host files that
unsandboxed programs also use. If such a program trusts what it finds there,
the app can change what that program does. Examples are a script in a directory
on your `PATH` (`~/.local/bin`) or a document an unsandboxed program opens
later. So are plugins, extensions, themes and configuration that such a program
loads (`~/.local/share/<x>`, `~/.config/<x>`). That is a way out of the
sandbox, under Flatpak and under flatnix.

flatnix drops some Flathub grants for this reason. These are well-known
locations that the host runs code from by itself, such as autostart, systemd
user units and shell start-up files. A compositor's configuration and IPC
socket (Hyprland's, sway's, niri's, i3's) are too. [Trade-off
4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)
has the others.

Flathub's other grants are applied. That includes narrow ones that a
particular host program may load code or commands from, such as a directory a
tool reads plugins from. The report marks the broad ones:

- `host` and `host-root` with `CHECK: not meaningfully sandboxed`, even
  read-only ([trade-off 6.2](security-tradeoffs/06-host-exposure.md#62-filesystemshost-and-host-root))
- a writable `home`, `xdg-config` or `xdg-data` with
  `NOTE: write access to your home`
- the others with `NOTE`

Check the Flathub permissions of an app before you trust it, and narrow them
with `apps.<name>.permissions` (`--nofilesystem=...`).

flatnix also applies every grant you add yourself. It can't know at build
time which unsandboxed program uses which path, so the report marks the
grants you add.

### Writable grants into your home directory

The report marks every writable grant into your home directory that
`apps.<name>.permissions` or `apps.<name>.extraBinds` add, with
`NOTE: writable home grant added by security.flatnix.apps.<name>...`. It
lists them under "Writable home grants added by this configuration"
(`userHomeGrants` in `report.json`). These grants count:

- `home`, `host`, `host-root`, `~/...` and `xdg-*` except `xdg-run`
- an absolute path whose first component is `home` or `root`, whichever
  user's home it is in, such as `--filesystem=/home/alice/.local/bin` or an
  `rw` `extraBinds` source `/home/alice/x`. `/homework` does not count.
- `/var`, `/var/home` and paths under `/var/home`, for systems where `/home`
  links to `/var/home`

Read-only grants, grants revoked by a later entry and grants outside the
home directory are not marked. If `users.users.<name>.home` is somewhere
else, an absolute path into it is not recognised. Spell home paths with
`~/`.

### Grants into the runtime directory

The report also marks every grant into the runtime directory that
`apps.<name>.permissions` or `apps.<name>.extraBinds` add. These are
`xdg-run/<x>`, `/run/user/<uid>/<x>` and an `extraBinds` source in
`$XDG_RUNTIME_DIR`. The line is
`NOTE: runtime-directory grant added by security.flatnix.apps.<name>...`.
The report lists them under "Runtime-directory grants added by this
configuration" (`runtimeDirGrants` in `report.json`).

`host` and `host-root` count too, in any mode. They bind the host's `/`,
your runtime directory included, at `/run/host/root`. Their row shows
`CHECK: not meaningfully sandboxed` in place of this line and the writable
home line.

Read-only grants are marked here because the sockets there belong to host
services. A read-only bind does not keep the app from connecting to them. A
service that starts programs on request is a way out of the sandbox. A
compositor's IPC socket is one. Hyprland's (`xdg-run/hypr`), sway's
(`xdg-run/sway-ipc.*`), niri's (`xdg-run/niri.*`) and i3's (`xdg-run/i3`)
get `NOTE: compositor IPC socket: runs programs outside any sandbox` instead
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

The library does not install `flatnix` and `flatnix-migrate`. Only the modules
do. To give an app its old settings, close it and copy them by hand, from
`~/.config/<dir>` to `~/.var/app/<appId>/config/<dir>` and from
`~/.local/share/<dir>` to `~/.var/app/<appId>/data/<dir>`. A directory that the
app's permissions persist (`--persist`) keeps its name. Firefox's `~/.mozilla`
goes to `~/.var/app/<appId>/.mozilla`.

`overlays.default` adds `flatnix-run`, `flatnix-mkprofile`,
`flatnix-seccomp-filters`, `flatnix-flathub-db` and `flatnixLib` to a
package set. The modules do not need the overlay.

On NixOS with the module imported and `security.flatnix.enable = false`,
evaluation warns about wrappers of the library in
`environment.systemPackages` and lists what the module would add. Wrappers
made with `config.security.flatnix.wrapPackage` give no warning. To get the
rest of the module for the same few apps, use
[`onlyListedApps`](#sandbox-only-some-apps).

The library's arguments are documented in [`lib/README.md`](../lib/README.md)
and [`interfaces.md`](interfaces.md) §4.
