# Moving to flatnix

How to switch to flatnix from unsandboxed apps, from nixpak or
nix-bwrapper, from firejail, and from Flatpak. How these tools differ is
in [`comparison.md`](comparison.md).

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

Once `security.flatnix.enable = true` is set, the GUI apps in the
declarative package lists run sandboxed, except the
[built-in excludes and desktop components](flatpak-comparison.md#what-stays-unsandboxed).
Each sandboxed app keeps its settings and data in `~/.var/app/<appId>`.
It therefore starts empty the first time: what it wrote to `~/.config/<x>` before is still there, but the app
no longer sees it.

`flatnix-migrate`, installed with the module, copies the parts you choose
into the app's directory. It shows the plan and asks before it copies:

```sh
flatnix-migrate --list                         # the installed flatnix apps
flatnix-migrate example ~/.config/example      # shows the plan, asks before copying
```

It copies and never moves, keeps existing files unless you pass
`--force`, and refuses paths the app reads from the host anyway. It knows
nothing about particular apps: which paths an app uses is up to you. The
full description is in [Moving existing app data](configuration.md#moving-existing-app-data); the code is
`migrate/flatnix_migrate.py`.

To try flatnix on one app before you turn it on for all of them, see
[`faq.md`](faq.md#can-i-try-it-on-one-app-first).

## From nixpak or nix-bwrapper

### Do not stack the two sandboxes

Use one sandbox per app. A bubblewrap inside flatnix's sandbox cannot set
up its namespaces: flatnix starts the app with `--disable-userns`, and its
seccomp filter blocks `unshare` and `clone(CLONE_NEWUSER)`
([Gecko's content sandbox](apps.md#geckos-content-sandbox)). flatnix
still wraps a package whose desktop entries start bubblewrap themselves
(nixpak's shape), so such an app does not start; the report marks it
`CHECK` and names the choices below
([security-tradeoffs.md §7.3](security-tradeoffs/07-fhs-mode-and-steam.md#73-apps-already-sandboxed-by-another-bubblewrap-wrapper)).
A `buildFHSEnv` package (nix-bwrapper's shape) runs in FHS mode instead:
flatnix runs its root in its own sandbox and does not apply the package's
bubblewrap options (§7.1).

For each app, choose one:

- **Move it to flatnix.** Remove the wrapper from your configuration and
  put the plain package (`pkgs.foo`) in `environment.systemPackages`,
  `users.users.<name>.packages` or `home.packages`. flatnix wraps it.
- **Keep the old wrapper.** Leave it in your configuration and tell flatnix
  to leave it alone: `security.flatnix.exclude = [ myWrappedFoo ];` (the
  option takes packages as well as names), or
  `security.flatnix.apps.<name>.enable = false;` with the package's name.
  The report then lists it as not wrapped.

`vm-compat` tests both shapes with small stand-ins, not with the real
tools. Check the package's line in the report.

### Mapping the options

flatnix starts from the app's Flathub permissions (or the strict profile)
and applies `security.flatnix.apps.<name>.permissions` on top, in the
syntax of `flatpak override` ([Permission syntax](configuration.md#permission-syntax)). Often you need
none of your old options. Compare with the report first, then add only
what is missing.

| nixpak | nix-bwrapper | flatnix |
|---|---|---|
| `dbus.policies.<name> = "talk"` | `dbus.session.talks` | `--talk-name=<name>` |
| `dbus.policies.<name> = "own"` | `dbus.session.owns` | `--own-name=<name>` |
| `dbus.policies.<name> = "see"` | none | none; `--talk-name` is the nearest, and broader |
| `dbus.rules.call`, `dbus.rules.broadcast` | `dbus.session.calls`, `broadcasts` | none: flatnix filters by bus name only, as Flatpak does |
| none | `dbus.system.talks` | `--system-talk-name=<name>` |
| `bubblewrap.bind.rw` | `mounts.readWrite` | `--filesystem=<path>`, or `extraBinds` with `mode = "rw"` |
| `bubblewrap.bind.ro` | `mounts.read` | `--filesystem=<path>:ro`, or `extraBinds` with `mode = "ro"` |
| a `[ src dest ]` pair | a host-to-sandbox mapping | `extraBinds = [ { src = …; dest = …; } ]` |
| `bubblewrap.bind.dev` | none: the host's `/dev` is bound ([build-fhsenv-bubblewrap][nb-fhs]) | `--device=dri` (or `all`, `input`, `kvm`, `usb`), or `extraBinds` with `mode = "dev"` |
| `bubblewrap.network = true` | `fhsenv.opts.unshareNet = false` | `--share=network` |
| `bubblewrap.network = false` | `fhsenv.opts.unshareNet = true` | `--unshare=network` |
| `pasta.*` | none | none: an app has the host's network or none |
| `bubblewrap.sockets.wayland`, `x11`, `pulse` | `sockets.wayland`, `x11`, `pulseaudio` | `--socket=wayland`, `--socket=x11`, `--socket=pulseaudio` |
| `bubblewrap.sockets.pipewire` | `sockets.pipewire` | `--filesystem=xdg-run/pipewire-0` |
| `flatpak.appId` | `app.id` | `apps.<name>.appId` |
| `bubblewrap.env` | `app.env` | `apps.<name>.environment` |

Notes:

- **Prefer `--filesystem` to `extraBinds`.** Portals understand
  `--filesystem` grants; `extraBinds` is a flatnix extension that is not
  written to `/.flatpak-info` (`modules/common-options.nix`,
  `extraBinds`).
- **Paths.** `extraBinds` takes absolute paths, `~/…` (your home) and
  `$XDG_RUNTIME_DIR/…`, expanded at launch. It refuses `/`, the whole home
  directory, `/run`, the runtime directory itself and the sandbox's own
  sockets ([Permission syntax](configuration.md#permission-syntax)). nixpak's `sloth` values have no
  equivalent beyond these prefixes.
- **X11.** nix-bwrapper's `sockets.x11` starts a separate
  `xwayland-satellite` for the app. flatnix's `--socket=x11` gives the
  host's X server instead, and the X11 policy may take it away again for
  an app that also declares Wayland ([X11 policy](flatpak-comparison.md#x11-policy)). This is a
  step down for X11-only apps; see [`comparison.md`](comparison.md#x11-isolation).
- **The app's data.** nixpak and nix-bwrapper keep data where your binds
  put it (nix-bwrapper's `mounts.sandbox` creates directories under
  `~/.bwrapper/<bwrapPath>`).
  flatnix uses `~/.var/app/<appId>`. Copy it with `flatnix-migrate --to`,
  which takes any source path and one destination below the app's
  directory:

  ```sh
  flatnix-migrate --to config/example example ~/.bwrapper/example/config/example
  ```

## From firejail

A firejail-wrapped program cannot run inside a flatnix sandbox. firejail
is a setuid-root program, installed by `programs.firejail` as a wrapper in
`/run/wrappers` ([nixpkgs firejail.nix][nx-firejail]). The flatnix sandbox
does not contain `/run/wrappers`, and bwrap sets `no_new_privs`, so a
setuid bit would have no effect there ([Gamescope](apps.md#gamescope)).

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

firejail's own options are in [firejail(1)][fj-man]. What flatnix does
with the package `programs.firejail` generates for `wrappedBinaries` is
not tested; check the report if you keep firejail for other programs.

## From Flatpak or nix-flatpak

### Shared data

A nixpkgs app that flatnix matches to a Flathub app gets that app's ID.
It then shares `~/.var/app/<appId>` and the per-app runtime directories
with the installed Flatpak of the same ID ([Same app ID as an installed Flatpak](flatpak-comparison.md#same-app-id-as-an-installed-flatpak)). No copy is needed: the flatnix app finds the
Flatpak's settings and data where it left them.

Check the version first. The Flathub build and the nixpkgs build are
often different versions. An app may not read data that a newer version
wrote, or may convert it so that the newer version cannot read it any
more. If you go from a newer Flathub version to an older nixpkgs one,
back up `~/.var/app/<appId>` first.

### Overrides and Flatseal

Override files written by `flatpak override`, Flatseal or nix-flatpak's
`services.flatpak.overrides` still apply to the flatnix app, but only
their restrictions. Their grants do not ([`flatpak override` and Flatseal files](configuration.md#flatpak-override-and-flatseal-files);
[`architecture.md`](architecture.md) §6.11). Move every grant you rely on
into `security.flatnix.apps.<name>.permissions`. A broken override file
stops the launch with exit status 125, and so does one that cannot be read.

### Keeping `services.flatpak` next to flatnix

Both can run on one system. With `services.flatpak.enable` (or nix-flatpak)
flatnix gives way:

- **Spawn** for flatnix apps is off, with a warning, because both portals
  need the same bus name. Chromium-based browsers are then left
  unsandboxed by default and Electron apps run with Chromium's sandbox
  switched off. `security.flatnix.spawn.interceptFlatpakPortal = true`
  brings Spawn back ([Chromium and Electron apps](apps.md#chromium-and-electron-apps);
  [`spawn.md`](spawn.md) §2.2; tests `vm-spawn-intercept`).
- **The `flatpak` shim** is off. Autostart entries and launchers that
  flatnix apps create through portals then reach the real Flatpak: they
  fail, or start an installed Flatpak of the same app ID with that
  Flatpak's permissions. `flatpakShim.enable = true` turns it on ([Background apps, autostart and launchers](desktop-integration.md#background-apps-autostart-and-launchers); test `vm-background-flatpak`).
- **Steam** needs Spawn: set `interceptFlatpakPortal` as above ([Steam](apps.md#steam)).
- **App IDs.** While a Flatpak is installed, flatnix refuses to start an
  app whose ID only the package claims and which equals the Flatpak's
  ([Same app ID as an installed Flatpak](flatpak-comparison.md#same-app-id-as-an-installed-flatpak)).

Then remove the Flatpak (or its `services.flatpak.packages` entry) once the
flatnix app works. Its data stays in `~/.var/app/<appId>`.

[nb-fhs]: https://github.com/Naxdy/nix-bwrapper/blob/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9/build-fhsenv-bubblewrap/default.nix
[nx-firejail]: https://github.com/NixOS/nixpkgs/blob/a349d4b3ce421fa2a68b233bf13609665ebf0884/nixos/modules/programs/firejail.nix
[fj-man]: https://github.com/netblue30/firejail/blob/0.9.82.2/src/man/firejail.1.in
