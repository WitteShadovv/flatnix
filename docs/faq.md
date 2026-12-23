# Frequently asked questions

Short answers to the questions people ask before and just after they
install flatnix, with links to the full explanation.

- [Will it work for me?](#will-it-work-for-me)
- [How do I start a new system with flatnix?](#how-do-i-start-a-new-system-with-flatnix)
- [Does my GPU work? What about NVIDIA?](#does-my-gpu-work-what-about-nvidia)
- [Does it work with Home Manager on another distribution?](#does-it-work-with-home-manager-on-another-distribution)
- [Do browser extensions that talk to native programs work, such as password managers?](#do-browser-extensions-that-talk-to-native-programs-work-such-as-password-managers)
- [Does it work with `programs.firefox`?](#does-it-work-with-programsfirefox)
- [How do I turn it off for one app?](#how-do-i-turn-it-off-for-one-app)
- [How much slower do apps start?](#how-much-slower-do-apps-start)
- [Can I keep `services.flatpak` next to it?](#can-i-keep-servicesflatpak-next-to-it)
- [What about Chromium and Electron apps?](#what-about-chromium-and-electron-apps)
- [Can I try it on one app first?](#can-i-try-it-on-one-app-first)

## Will it work for me?

What has been tested, per desktop and per kind of app, and the one setting
each needs. "VM-tested" means a NixOS VM test in `tests/vm` runs it in CI;
"untested" means no test and no report yet, not that it fails. The VM
tests run their apps in a headless sway session with the GTK portal
backend (`tests/vm/common.nix`), and so does the weekly
[app matrix](app-matrix-results.md) of Flathub's 100 most installed apps.

| Setup | Status | What you need |
|---|---|---|
| sway | VM-tested: every VM test and the app matrix run in it | `xdg.portal` with a backend, as in the [Quick start](../README.md#quick-start) |
| Hyprland, niri, labwc, river and other compositors besides sway | Untested. They offer the Wayland security context, as sway does ([Firefox-based browsers](apps.md#firefox-based-browsers), "Wayland") | `xdg.portal` with a backend, as for sway |
| GNOME (Mutter) | Untested | Nothing beyond `security.flatnix.enable`: GNOME sets up the portal. Mutter has no Wayland security context, so apps get the raw Wayland socket and `flatnix doctor` warns ([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)). Keep `wayland.securityContext` at `"auto"` |
| KDE Plasma (KWin) | Untested. KWin offers the security context | Nothing beyond `security.flatnix.enable`: Plasma sets up the portal |
| Firefox | VM-tested, headless (`vm-userns`, `vm-compat`) | Nothing. For `programs.firefox.policies`, one `extraBinds` entry ([below](#does-it-work-with-programsfirefox)) |
| Chromium and Electron apps | VM-tested with a window, without GPU (`vm-zypak`, `vm-electron`) | Nothing, as long as Spawn is available (the default). Electron older than 38 needs its own Wayland flag or `apps.<name>.x11 = "flatpak"` ([Known issues by kind](compatibility.md#known-issues-by-kind)) |
| Steam, Proton | Partly: `vm-steam-fhs` tests only the offline bootstrap; no login, no games, no Proton | `apps.steam.spawn = "all"` and `apps.steam.x11 = "flatpak"` ([Steam](apps.md#steam)); next to `services.flatpak` also `spawn.interceptFlatpakPortal = true` |
| Apps that need X11 (Java, Tk, Zoom) | Known issue under the default X11 policy | `apps.<name>.x11 = "flatpak"` ([Apps that need X11](apps.md#apps-that-need-x11)) |
| NVIDIA | Untested: only Mesa's software renderers are tested ([below](#does-my-gpu-work-what-about-nvidia)) | Nothing known; the device nodes and `/run/opengl-driver` are bound as for any GPU |
| Ubuntu 23.10 and later (standalone Home Manager) | Untested; AppArmor restricts user namespaces, and no app starts until they are allowed | An AppArmor profile for the store `bwrap` (recommended), or the sysctl ([trade-off 1.4](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)) |

If your setup works or fails, an issue saying so helps the next reader
([`compatibility.md`](compatibility.md) lists apps by status).

## How do I start a new system with flatnix?

Use the flake template:

```sh
nix flake init -t github:WitteShadovv/flatnix
```

It writes a `flake.nix` and a `configuration.nix` for a NixOS system with
flatnix, xdg-desktop-portal and one sample app (gnome-calculator). Try it
as a VM:

```sh
nixos-rebuild build-vm --flake .#flatnix-demo && ./result/bin/run-*-vm
```

The comments in its `flake.nix` say how to log in and how to adapt it to
a real machine (the platform, the file systems and the boot loader). For
an existing system, follow the [Quick start](../README.md#quick-start).

## Does my GPU work? What about NVIDIA?

An app with `--device=dri` (3698 of the 4199 Flathub apps in the vendored
database have it or `all`, and so does the strict profile) gets
the same device nodes as under Flatpak, if they exist on the host:
`/dev/dri`, `/dev/udmabuf`, `/dev/mali`, `/dev/mali0`, `/dev/umplock`,
`/dev/nvidiactl`, `/dev/nvidia-modeset`, `/dev/nvidia-uvm`,
`/dev/nvidia-uvm-tools`, `/dev/kfd` and `/dev/nvidia0` to `/dev/nvidia19`
(`launcher/src/run/mod.rs`, `DRI_DEVICES` and the loop that binds them).
`/dev/ntsync` is bound for every app when it exists.

The driver libraries come from the host: flatnix mounts
`/run/opengl-driver` (and `/run/opengl-driver-32`) with their closure in
every graphical app ([`architecture.md`](architecture.md) §6.4). That is where NixOS
puts the drivers of `hardware.graphics`, including NVIDIA's.

Only Mesa's software renderers are tested: `vm-gpu` runs `eglinfo` and
`vulkaninfo` against llvmpipe and lavapipe on a virtual GPU
(`tests/vm/README.md`). No real GPU, and no NVIDIA driver, has been tested
([Not covered](../tests/vm/README.md#not-covered) in the VM test list).

If your GPU does not work in a sandboxed app, open a bug report with:

- `FLATNIX_DEBUG=1 <app> 2>&1` (remove personal paths first);
- `flatnix-run --profile <profile> --print-bwrap-args`, which shows the
  device nodes and driver paths that are bound ([Debugging commands](troubleshooting.md#debugging-commands));
- `ls -l /dev/dri /dev/nvidia*` on the host, and your `hardware.graphics`
  and `hardware.nvidia` settings.

## Does it work with Home Manager on another distribution?

It should, but only the standalone Home Manager module on a NixOS VM is
tested (`vm-home-manager-standalone`). What it needs:

- **Unprivileged user namespaces.** bwrap cannot start without them. On
  NixOS the module checks this; elsewhere nothing checks it for you.
  Ubuntu 24.04 restricts them through AppArmor; `CONTRIBUTING.md` notes
  `sysctl kernel.apparmor_restrict_unprivileged_userns=0`, which lifts the
  restriction for every program on the machine, not just for flatnix.
- **An xdg-desktop-portal with a backend for your desktop.** Without the
  document portal, apps on the strict profile cannot open files, and the
  launcher warns at start-up ([`flatnix doctor`](troubleshooting.md#run-flatnix-doctor-first); [Standalone Home Manager](configuration.md#standalone-home-manager)).
- **Drivers and fonts.** Without `/etc/flatnix/host.json` the launcher
  computes the host closures with `nix-store -qR` and caches them ([Standalone Home Manager](configuration.md#standalone-home-manager)). The GPU drivers come from
  `/run/opengl-driver`, which other distributions usually do not have;
  flatnix brings no drivers of its own. Apps see the system fonts in
  `/usr/share/fonts` (as under Flatpak), your font directories and the
  fonts Home Manager installs in your profile
  ([security-tradeoffs 6.10](security-tradeoffs/06-host-exposure.md#610-host-fonts-system-fonts-and-your-nix-profiles-fonts)).
  Home Manager's `LOCALE_ARCHIVE_2_27` reaches the app, so it gets your
  locale.

## Do browser extensions that talk to native programs work, such as password managers?

Not tested. What the code does:

- **Flathub grants that write native-messaging manifests are not
  applied.** Some password managers' Flathub entries grant write access to
  browsers' `NativeMessagingHosts` directories so that they can install
  their browser integration. A program there runs whenever the browser
  starts it, so flatnix drops these grants. Bitwarden is one of the apps
  affected ([`architecture.md`](architecture.md) §5.3, the "Trade-off"
  paragraph). `apps.<name>.permissions` grants one back, for a package
  you trust.
- **Manifests a sandboxed package ships are rewritten.** If the manifest's
  `"path"` is one of the package's programs, it is pointed at the flatnix
  wrapper, so the native host runs in that app's sandbox; other manifests
  that would start the package's programs are removed
  ([`lib/README.md`](../lib/README.md), "Other launch points").
- **A sandboxed browser cannot start another flatnix app.** The launcher
  refuses to run inside a sandbox (`/.flatpak-info exists`,
  `launcher/src/run/mod.rs`). A native host that is part of the browser's
  own package (such as one added with
  `programs.firefox.nativeMessagingHosts.packages`, which builds it into
  the Firefox package) runs inside the browser's sandbox, with the
  browser's permissions. To talk to the password manager it then needs
  the socket that the password manager listens on; grant that path with
  `apps.<name>.permissions`. The report marks such a grant ([Sharing data with unsandboxed programs](configuration.md#sharing-data-with-unsandboxed-programs)).

If you get this working, or it fails, please open an issue with what you
granted.

## Does it work with `programs.firefox`?

Yes, as far as the package goes: `programs.firefox` adds its final package
to `environment.systemPackages`, and flatnix wraps it like any other
package, matched to Flathub's `org.mozilla.firefox`
(`lib/data/aliases.json`). Firefox from the binary cache is run in
`vm-userns` (installed directly) and in `vm-compat` (through
`programs.firefox`); `eval-programs-modules` also checks a custom
`programs.firefox.package` and `programs.thunderbird`.
Settings that the module builds into the package (`autoConfig`,
`nativeMessagingHosts.packages`) are part of its store closure, so they
are in the sandbox too.

`programs.firefox.policies` (and `preferences` and `languagePacks`, which
the module turns into policies) are written to
`/etc/firefox/policies/policies.json`. The sandbox has its own small `/etc`
([Different from Flatpak](flatpak-comparison.md#different-from-flatpak)), so Firefox does not see that file
unless you bind it in. Firefox sees `/.flatpak-info` in the sandbox and
then reads its system configuration from `/app/etc/firefox`, as Flathub's
Firefox does, so bind the directory there:

```nix
security.flatnix.apps.firefox.extraBinds = [
  { src = "/etc/firefox"; dest = "/app/etc/firefox"; mode = "ro"; }
];
```

A read-only `extraBinds` of an `environment.etc` directory is re-created in
the sandbox with the store files behind it
([`architecture.md`](architecture.md) §6.11). `vm-sandbox` tests this with
a `policies.json` from `environment.etc`. `vm-compat` checks that Firefox
applies a preference from `programs.firefox` with this entry and does not
see the file without it. A bind to `/etc/firefox` itself makes the file
readable in the sandbox, but Firefox does not read it there.

Firefox's own content sandbox and `allowUserNamespaces` are explained in
[Firefox-based browsers](apps.md#firefox-based-browsers).

## How do I turn it off for one app?

Any of these ([Common tasks](configuration.md#common-tasks)):

```nix
security.flatnix.apps.gimp.enable = false;   # by package name
security.flatnix.exclude = [ "gimp" ];      # names or packages
```

or `passthru.flatnixSkip = true` on the package, which also warns until
`exclude` lists the package. The report then lists the app as not wrapped. Turning an app off is also the first step to find out
whether the sandbox causes a problem ([Debugging commands](troubleshooting.md#debugging-commands)).

## How much slower do apps start?

With a warm cache, about 50 to 75 ms more than running the program
directly; with empty caches, about 0.3 s more; the first launch after a
reboot can take up to about a second. Most of it is bwrap setting up one
mount per store path. Evaluating a system with flatnix costs roughly 10 %
more CPU time and memory than without it.
`FLATNIX_DEBUG=1` prints millisecond timestamps if you want to measure
your own apps. [`performance.md`](performance.md) has the numbers, how
they were measured, and how to rerun them.

## Can I keep `services.flatpak` next to it?

Yes. flatnix then turns off its Spawn portal and its `flatpak` shim, with a
warning, and leaves Flatpak alone. A Flatpak and a flatnix app with the
same app ID share `~/.var/app/<appId>`. The consequences for Chromium,
Electron and Steam, and the options that bring Spawn back, are in
[`migrating.md`](migrating.md#keeping-servicesflatpak-next-to-flatnix).

## What about Chromium and Electron apps?

They are sandboxed, and by default they keep Chromium's own sandbox:
flatnix starts them through zypak, which runs every renderer in a Spawn
sub-sandbox ([Chromium and Electron apps](apps.md#chromium-and-electron-apps); [`spawn.md`](spawn.md) §6).
`vm-zypak` checks the renderers of chromium, element-desktop and
signal-desktop (Chromium's seccomp filter on top of flatnix's, their own
pid and network namespaces), and that chromium's chrome://sandbox page
says "You are adequately sandboxed".

Without Spawn (next to `services.flatpak`, unless
`spawn.interceptFlatpakPortal` is set) browsers are left unsandboxed and
Electron apps run with Chromium's sandbox switched off. The report marks
both with `CHECK`. `chromiumSandbox.browsers = "disabled"` keeps browsers
sandboxed in that case.

## Can I try it on one app first?

Yes. Without enabling the module, wrap one package with the library and
install the result:

```nix
environment.systemPackages = [
  (flatnix.lib.wrapPackage { inherit pkgs; package = pkgs.gnome-calculator; })
];
```

([Using the library without the modules](configuration.md#using-the-library-without-the-modules); `flake.nix`, `lib.wrapPackage`.)
This is how `tests/probe/PARITY.md` compared four apps with their Flathub
builds.

Without the module you get the sandbox, but not the rest:

- no report and no `flatnix-migrate` index;
- no Spawn portal, so a Chromium-based browser is not wrapped and an
  Electron app runs with Chromium's sandbox off (the library's defaults,
  `lib/wrapPackage.nix`, `defaultChromiumSandbox`);
- no `/etc/flatnix/host.json`, so the first launch computes the GPU and
  font closures with `nix-store -qR`.

On NixOS, while `security.flatnix.enable` is `false`, evaluation warns
about such wrappers in `environment.systemPackages` and lists what the
module would add.

When you then enable the module, replace the library wrapper with the
plain package. The module wraps it with its own settings. A wrapper made
with other settings would only be passed through, with a warning and a
report `CHECK`
([security-tradeoffs.md 5.6](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping)).
