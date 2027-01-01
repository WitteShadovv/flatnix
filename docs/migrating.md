# Moving to flatnix

How to switch to flatnix from unsandboxed apps, nixpak or nix-bwrapper,
firejail and Flatpak, and how to go back ([Undoing flatnix](#undoing-flatnix)).
[`comparison.md`](comparison.md) shows how these tools differ.

Before and after every step, build the report and read its `CHECK` lines
(see [Quick start](../README.md#quick-start)):

```sh
nix build .#nixosConfigurations.myhost.config.system.build.flatnixReport
cat result/report.txt
```

On NixOS the report builds with `security.flatnix.enable = false` too, so
you can see what flatnix would do before you turn it on.
[Reading the report](troubleshooting.md#reading-the-report) explains its
lines.

## From unsandboxed apps

Once `security.flatnix.enable = true` is set, the GUI apps in the declarative
package lists run sandboxed. A few
[stay unsandboxed](flatpak-comparison.md#what-stays-unsandboxed), mainly the
built-in excludes.
Each sandboxed app keeps its settings and data in `~/.var/app/<appId>`, so it
starts empty the first time. What it wrote to `~/.config/<x>` before is still
there, but the app no longer sees it.

`flatnix-migrate`, installed with the module, copies the parts you choose
into the app's directory. It shows the plan and asks before it copies:

```sh
flatnix-migrate --list                         # the installed flatnix apps
flatnix-migrate example ~/.config/example      # shows the plan, asks before copying
```

It copies and never moves. It keeps existing files unless you pass `--force`,
and refuses paths the app reads from the host anyway. It does not know which
paths an app uses, so you name them. See
[Moving existing app data](configuration.md#moving-existing-app-data). The
code is `migrate/flatnix_migrate.py`.

To try flatnix on one app before you turn it on for all of them, see
[`faq.md`](faq.md#can-i-try-it-on-one-app-first).

## From nixpak or nix-bwrapper

### Do not stack the two sandboxes

Use one sandbox per app. A bubblewrap inside flatnix's sandbox can't set up
its namespaces. flatnix starts the app with `--disable-userns`, and its
seccomp filter blocks `unshare` and `clone(CLONE_NEWUSER)`
([Gecko's content sandbox](apps.md#geckos-content-sandbox)).

- **nixpak's shape**: the package's desktop entries start bubblewrap
  themselves. flatnix still wraps it, so the app does not start. The report
  marks it `CHECK` and names the choices below
  ([security-tradeoffs.md §7.3](security-tradeoffs/07-fhs-mode-and-steam.md#73-apps-already-sandboxed-by-another-bubblewrap-wrapper)).
- **nix-bwrapper's shape**: a `buildFHSEnv` package. It runs in FHS mode.
  flatnix runs its root in its own sandbox and does not apply the package's
  bubblewrap options (§7.1).

For each app, choose one:

- **Move it to flatnix.** Remove the wrapper from your configuration and
  put the plain package (`pkgs.foo`) in `environment.systemPackages`,
  `users.users.<name>.packages` or `home.packages`. flatnix wraps it.
- **Keep the old wrapper.** Leave it in your configuration and set
  `security.flatnix.exclude = [ myWrappedFoo ];`. The option takes packages as
  well as names. You can also set
  `security.flatnix.apps.<name>.enable = false;` with the package's name. The
  report then lists it as not wrapped.

`vm-compat` tests both shapes with small stand-ins, not with the real tools,
so check the package's line in the report.

### Mapping the options

flatnix starts from the app's Flathub permissions (or the strict profile) and
applies `security.flatnix.apps.<name>.permissions` on top, in the syntax of
`flatpak override` ([Permission syntax](configuration.md#permission-syntax)).
You often need none of your old options. Look at the report first, then add
only what is missing.

| nixpak | nix-bwrapper | flatnix |
|---|---|---|
| `dbus.policies.<name> = "talk"` | `dbus.session.talks` | `--talk-name=<name>` |
| `dbus.policies.<name> = "own"` | `dbus.session.owns` | `--own-name=<name>` |
| `dbus.policies.<name> = "see"` | none | none. `--talk-name` is the nearest, and broader. |
| `dbus.rules.call`, `dbus.rules.broadcast` | `dbus.session.calls`, `broadcasts` | none: flatnix filters by bus name only, as Flatpak does |
| none | `dbus.system.talks` | `--system-talk-name=<name>` |
| `bubblewrap.bind.rw` | `mounts.readWrite` | `--filesystem=<path>`, or `extraBinds` with `mode = "rw"` |
| `bubblewrap.bind.ro` | `mounts.read` | `--filesystem=<path>:ro`, or `extraBinds` with `mode = "ro"` |
| a `[ src dest ]` pair | a host-to-sandbox mapping | `extraBinds = [ { src = …; dest = …; } ]` |
| `bubblewrap.bind.dev` | none: the host's `/dev` is bound ([build-fhsenv-bubblewrap][nb-fhs]) | `--device=dri` (or `all`, `input`, `kvm`, `usb`), or `extraBinds` with `mode = "dev"` |
| `bubblewrap.network = true` | `fhsenv.opts.unshareNet = false` | `--share=network` |
| `bubblewrap.network = false` | `fhsenv.opts.unshareNet = true` | `--unshare=network` |
| `pasta.*` | none | `apps.<name>.network = "no-loopback"` or `"no-lan"` starts pasta with fixed settings ([Network control](configuration.md#network-control)) |
| `bubblewrap.sockets.wayland`, `x11`, `pulse` | `sockets.wayland`, `x11`, `pulseaudio` | `--socket=wayland`, `--socket=x11`, `--socket=pulseaudio` |
| `bubblewrap.sockets.pipewire` | `sockets.pipewire` | `--filesystem=xdg-run/pipewire-0` |
| `flatpak.appId` | `app.id` | `apps.<name>.appId` |
| `bubblewrap.env` | `app.env` | `apps.<name>.environment` |

Notes:

- **Prefer `--filesystem` to `extraBinds`.** Portals understand
  `--filesystem` grants. `extraBinds` is a flatnix extension that is not
  written to `/.flatpak-info` (`modules/common-options.nix`, `extraBinds`).
- **Paths.** `extraBinds` takes absolute paths, `~/…` (your home) and
  `$XDG_RUNTIME_DIR/…`, expanded at launch. It refuses `/`, the whole home
  directory, `/run`, the runtime directory itself and the sandbox's own
  sockets ([Extra binds](configuration.md#extra-binds)). nixpak's `sloth`
  values have no equivalent beyond these prefixes.
- **X11.** nix-bwrapper's `sockets.x11` starts a separate
  `xwayland-satellite` for the app. flatnix's `--socket=x11` gives the host's
  X server instead, which is weaker for X11-only apps
  ([`comparison.md`](comparison.md#x11-isolation)). The X11 policy may take it
  away again for an app that also declares Wayland
  ([X11 policy](flatpak-comparison.md#x11-policy)).
- **The app's data.** nixpak and nix-bwrapper keep data where your binds put
  it. nix-bwrapper's `mounts.sandbox` creates directories under
  `~/.bwrapper/<bwrapPath>`. flatnix uses `~/.var/app/<appId>`. Copy the data
  with `flatnix-migrate --to`, which takes any source path and one destination
  below the app's directory:

  ```sh
  flatnix-migrate --to config/example example ~/.bwrapper/example/config/example
  ```

## From firejail

A firejail-wrapped program can't run inside a flatnix sandbox. firejail is a
setuid-root program that `programs.firejail` installs as a wrapper in
`/run/wrappers` ([nixpkgs firejail.nix][nx-firejail]). The flatnix sandbox
does not contain `/run/wrappers`. A setuid bit would have no effect there
either, because bwrap sets `no_new_privs` ([Gamescope](apps.md#gamescope)).

For each app:

1. Remove it from `programs.firejail.wrappedBinaries`.
2. Install the plain package in a package list. flatnix wraps it.
3. Translate what your firejail profile changed, if the Flathub
   permissions in the report do not already cover it:

| firejail | flatnix (`apps.<name>.permissions`, unless noted) |
|---|---|
| `net none` | `--unshare=network` |
| `whitelist ${DOWNLOADS}` | `--filesystem=xdg-download` |
| `dbus-user filter` with `dbus-user.talk <name>` | `--talk-name=<name>` (flatnix filters the session bus unless the app has `--socket=session-bus`) |
| `nosound` | `--nosocket=pulseaudio` |
| `no3d` | `--nodevice=dri` |
| `x11 none` | `apps.<name>.x11 = "deny"` |

`xdg-download` is the folder that your `~/.config/user-dirs.dirs` names. Without
that file the app does not get it
([Saved files are gone](troubleshooting.md#saved-files-are-gone)).

[firejail(1)][fj-man] lists firejail's own options. No test covers how flatnix
treats the package that `programs.firejail` generates for `wrappedBinaries`.
Check the report if you keep firejail for other programs.

## From Flatpak or nix-flatpak

### Shared data

A nixpkgs app that flatnix matches to a Flathub app gets that app's ID. It
then shares `~/.var/app/<appId>` and the per-app runtime directories with the
installed Flatpak of the same ID
([Same app ID as an installed Flatpak](flatpak-comparison.md#same-app-id-as-an-installed-flatpak)).
You don't need to copy anything. The flatnix app finds the Flatpak's settings
and data where it left them.

Check the version first. The Flathub build and the nixpkgs build are often
different versions. An older version may fail to read newer data, or convert it
so that the newer version can't read it any more. If you go from a newer
Flathub version to an older nixpkgs one, back up `~/.var/app/<appId>` first.

### Overrides and Flatseal

Override files written by `flatpak override`, Flatseal or nix-flatpak's
`services.flatpak.overrides` still apply to the flatnix app, but only their
restrictions
([`flatpak override` and Flatseal files](configuration.md#flatpak-override-and-flatseal-files),
[`architecture.md`](architecture.md) §6.11). Move every grant you rely on into
`security.flatnix.apps.<name>.permissions`. An override file that is broken or
can't be read stops the launch with exit status 125.

### Keeping `services.flatpak` next to flatnix

Both can run on one system. With `services.flatpak.enable` (or nix-flatpak)
flatnix changes these defaults:

- **Spawn** for flatnix apps is off, with a warning, because both portals need
  the same bus name. Chromium-based browsers are then left unsandboxed by
  default, and Electron apps run with Chromium's sandbox switched off.
  `security.flatnix.spawn.interceptFlatpakPortal = true` brings Spawn back
  ([Chromium and Electron apps](apps.md#chromium-and-electron-apps),
  [`spawn.md`](spawn.md) §2.2, test `vm-spawn-intercept`).
- **The `flatpak` shim** is off. Autostart entries and launchers that flatnix
  apps create through portals then reach the real Flatpak. They fail, or start
  an installed Flatpak of the same app ID with that Flatpak's permissions.
  `flatpakShim.enable = true` turns the shim on
  ([Background apps, autostart and launchers](desktop-integration.md#background-apps-autostart-and-launchers),
  test `vm-background-flatpak`).
- **Steam** needs Spawn. Set `interceptFlatpakPortal` as above
  ([Steam](apps.md#steam)).
- **App IDs.** While a Flatpak is installed, flatnix refuses to start an app
  with the same ID if only the package claims that ID. See [Same app ID as an
  installed
  Flatpak](flatpak-comparison.md#same-app-id-as-an-installed-flatpak).

Remove the Flatpak (or its `services.flatpak.packages` entry) once the flatnix
app works. Use `flatpak uninstall <appId>` without `--delete-data`. The data
stays in `~/.var/app/<appId>`, where the flatnix app uses it.

### Flatpak can delete the data

Flatpak doesn't know the apps that flatnix runs. To Flatpak their directories in
`~/.var/app` look like the leftovers of an app that you removed:

- `flatpak uninstall --delete-data` without an app ID, also together with
  `--unused`, goes through `~/.var/app`. It offers to delete every directory that
  has no installed Flatpak. With `-y` it doesn't ask.
- `flatpak uninstall --delete-data <appId>` deletes the directory of that app,
  also if the flatnix app uses it now.
- Clean-up tools such as Warehouse list these directories as leftover data.

Flatpak deletes the app's portal permissions as well. There is no undo, so leave
out `--delete-data`. `flatpak uninstall --unused` alone is safe. If you want to
delete the data of one app that you no longer have, remove its directory in
`~/.var/app` by hand.


## Undoing flatnix

### Turning it off

For one app, set `security.flatnix.apps.<name>.enable = false` or add it to
`security.flatnix.exclude`. For all apps, set `security.flatnix.enable =
false`. Rebuild, then close and restart the apps. They run as the plain nixpkgs
packages again, with your full user rights, and read their settings from
`~/.config`, `~/.local/share` and the other usual places.

To remove flatnix completely, also drop these from your flake:

- `flatnix.nixosModules.default` (or the Home Manager module)
- the `flatnix` input
- the `flatnix.cachix.org` lines in `nix.settings`, if you added them

Turning it off deletes nothing. What an app wrote while it was sandboxed
stays in `~/.var/app/<appId>`, and the unsandboxed app does not see it.

### Finding the app IDs

Run `flatnix-migrate --list` before you turn flatnix off. It lists each
installed flatnix app with its app ID, from an index that goes away with the
module. Afterwards, `ls ~/.var/app` shows the directories. A directory can also
belong to a Flatpak with the same app ID.

### Copying settings back

`flatnix-migrate` copies only into `~/.var/app/<appId>` and has no reverse
mode. Close the app and copy back by hand. The directories map as in
[Moving existing app data](configuration.md#moving-existing-app-data), the
other way round:

| In `~/.var/app/<appId>` | Back to |
|---|---|
| `config/<x>` | `~/.config/<x>` |
| `data/<x>` | `~/.local/share/<x>` |
| `cache/<x>` | `~/.cache/<x>` (usually not worth copying) |
| `.local/state/<x>` | `~/.local/state/<x>` |
| `.<x>` (a persisted path) | `~/.<x>` |

For example, for an app whose settings live in `~/.config/example`:

```sh
app=org.example.App                       # from flatnix-migrate --list
# keep the copy from before flatnix, if there is one
[ -e ~/.config/example ] && mv ~/.config/example ~/.config/example.before-undo
cp -a ~/.var/app/$app/config/example ~/.config/example
```

`cp -a` keeps symbolic links as links. A link the app created inside its
directory may point to a path that only existed in the sandbox. Check the
version too. The nixpkgs package you go back to may be older than the one that
wrote the data. Keep the backup until the app has started once.

You can't copy back settings an app keeps in GSettings. In the sandbox GLib
writes them to `config/glib-2.0/settings/keyfile` in the app's directory
(`tests/vm/dconf.nix`). Outside the sandbox the app reads dconf again. Set the
few you need again in the app, or with `gsettings set`.

### A Flatpak of the same app ID

Flatpak uses `~/.var/app/<appId>` too ([Shared data](#shared-data)). If you go
from flatnix to the Flathub Flatpak of the same app, it finds the data where
the flatnix app left it. You don't need to copy anything, but check the
versions as above. If a Flatpak of that app is or was installed, its data is in
the same directory. Don't delete `~/.var/app/<appId>` until you are sure
neither uses it.

[nb-fhs]: https://github.com/Naxdy/nix-bwrapper/blob/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9/build-fhsenv-bubblewrap/default.nix
[nx-firejail]: https://github.com/NixOS/nixpkgs/blob/a349d4b3ce421fa2a68b233bf13609665ebf0884/nixos/modules/programs/firejail.nix
[fj-man]: https://github.com/netblue30/firejail/blob/0.9.82.2/src/man/firejail.1.in
