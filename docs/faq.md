# Frequently asked questions

**Before you install**

- [What state is flatnix in? Is it ready for daily use?](#what-state-is-flatnix-in-is-it-ready-for-daily-use)
- [Will it work for me?](#will-it-work-for-me)
- [Which apps have been tested?](#which-apps-have-been-tested)
- [Why not just use Flatpak, or nixpak?](#why-not-just-use-flatpak-or-nixpak)
- [How do I start a new system with flatnix?](#how-do-i-start-a-new-system-with-flatnix)
- [Can I try it on one app first?](#can-i-try-it-on-one-app-first)
- [Does it work with Home Manager on another distribution?](#does-it-work-with-home-manager-on-another-distribution)
- [Does it need flakes?](#does-it-need-flakes)
- [How much slower do apps start?](#how-much-slower-do-apps-start)
- [What happens to my apps' existing settings when I turn it on?](#what-happens-to-my-apps-existing-settings-when-i-turn-it-on)

**Security**

- [How is its security checked?](#how-is-its-security-checked)
- [What does it protect against, and what not?](#what-does-it-protect-against-and-what-not)
- [Do Flathub's permissions fit a nixpkgs build?](#do-flathubs-permissions-fit-a-nixpkgs-build)
- [Can a sandboxed app still read my home directory?](#can-a-sandboxed-app-still-read-my-home-directory)
- [Can a sandboxed app record from my microphone?](#can-a-sandboxed-app-record-from-my-microphone)
- [What happens when Flathub changes an app's permissions?](#what-happens-when-flathub-changes-an-apps-permissions)

**Using it**

- [Is my app sandboxed? How do I check?](#is-my-app-sandboxed-how-do-i-check)
- [Why is my app not sandboxed?](#why-is-my-app-not-sandboxed)
- [How do I give an app access to a folder?](#how-do-i-give-an-app-access-to-a-folder)
- [How do I turn it off for one app?](#how-do-i-turn-it-off-for-one-app)
- [Why are my app's settings gone?](#why-are-my-apps-settings-gone)
- [Does my GPU work? What about NVIDIA?](#does-my-gpu-work-what-about-nvidia)
- [Do browser extensions that talk to native programs work, such as password managers?](#do-browser-extensions-that-talk-to-native-programs-work-such-as-password-managers)
- [Does it work with `programs.firefox`?](#does-it-work-with-programsfirefox)
- [Can I keep `services.flatpak` next to it?](#can-i-keep-servicesflatpak-next-to-it)
- [What about Chromium and Electron apps?](#what-about-chromium-and-electron-apps)

**When something goes wrong**

- [My app does not start](#my-app-does-not-start)
- [My app starts, but cannot open files, play sound or reach the network](#my-app-starts-but-cannot-open-files-play-sound-or-reach-the-network)
- [How do I report a bug or a wrong app match?](#how-do-i-report-a-bug-or-a-wrong-app-match)

## What state is flatnix in? Is it ready for daily use?

flatnix is at version 0.4 and most of Flathub's popular apps
[start under it](#which-apps-have-been-tested). It is also easy to back out
of. `apps.<name>.enable = false` turns it off for one app and
`security.flatnix.enable = false` for all of them.
[Neither deletes anything](migrating.md#undoing-flatnix).

Options and defaults may change in minor releases
[until 1.0](releasing.md#11-version-numbers). Security fixes go to `main` and
the newest release line ([`SECURITY.md`](../SECURITY.md#supported-versions)). The README
lists [the limits](../README.md#status-and-limits).

## Will it work for me?

Most likely on sway, which is what CI uses. Other Wayland desktops should work
too but aren't in CI. This table shows what CI
covers and what each setup needs. "VM-tested" means that a NixOS VM test in
`tests/vm` covers it. "Not in CI" only means that no automated test runs
there.

| Setup | CI | What you need |
|---|---|---|
| sway | VM-tested. All VM tests and the [app matrix](app-matrix-results.md) run in a headless sway session. | `xdg.portal` with a backend as in the [Quick start](../README.md#quick-start) |
| Hyprland, niri, labwc, river and similar | Not in CI. They have the Wayland security context, like sway. Each compositor decides which privileged features (screen capture, virtual input) it hides from sandboxed apps. CI checks that for sway only (`vm-wayland`). | `xdg.portal` with a backend |
| GNOME | Not in CI. Its compositor has no Wayland security context, so apps get the raw Wayland socket and `flatnix doctor` warns ([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)). | Nothing extra. Keep `wayland.securityContext` at `"auto"`. |
| KDE Plasma | Not in CI. KWin has the security context and decides what to hide. | Nothing extra |
| Firefox | VM-tested, headless (`vm-userns`, `vm-compat`) | Nothing. `programs.firefox.policies` needs [one `extraBinds` entry](#does-it-work-with-programsfirefox). Part of Firefox's own content sandbox is off by default, as on Flathub. [`allowUserNamespaces`](apps.md#should-you-turn-it-on) brings it back at a cost. |
| Chromium and Electron apps | VM-tested with a window but no GPU (`vm-zypak`, `vm-electron`) | Nothing while Spawn is available, which is the default. Electron before 38 needs [its Wayland flag or X11](compatibility.md#known-issues-by-kind). |
| Steam, Proton | VM-tested up to Steam's offline bootstrap (`vm-steam-fhs`). Login, games and Proton are not in CI. | [`apps.steam.spawn = "all"` and `apps.steam.x11 = "flatpak"`](apps.md#steam). Next to `services.flatpak` also `spawn.interceptFlatpakPortal = true`. `spawn = "all"` lets Steam start copies of itself [with settings it chooses](security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam). |
| Java, Tk and other apps whose need for X11 the build can't detect | Known issue with the default X11 policy | [`apps.<name>.x11 = "flatpak"`](apps.md#apps-that-need-x11) |
| NVIDIA | Not in CI, which uses software rendering ([more](#does-my-gpu-work-what-about-nvidia)) | No known setting. The device nodes and `/run/opengl-driver` are bound as for any GPU. |
| Ubuntu 23.10 and later with standalone Home Manager | Not in CI. AppArmor restricts user namespaces and no app starts until you allow them. | An AppArmor profile for the store `bwrap`, or the sysctl that lifts the restriction for every program ([trade-off 1.4](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)) |

Spawn is the portal through which a sandboxed app starts new sandboxed
processes ([`spawn.md`](spawn.md)).

Please open an issue if your setup works or fails. It helps the next reader.

## Which apps have been tested?

- [`tested-apps.md`](tested-apps.md) lists Flathub's 300 most installed apps
  and whether each one starts under flatnix in a VM. "Starts" means that it
  showed a window for 10 seconds while the sandbox checks held. It doesn't
  mean that every feature works.
- [`compatibility.md`](compatibility.md) lists apps checked by hand or by a
  VM test and the settings some of them need.

An app on neither list may work just as well.

## Why not just use Flatpak, or nixpak?

flatnix is for apps you install from nixpkgs and want to keep installing that
way. It gives them the same kind of sandbox as Flatpak. Most apps that are on
Flathub need no configuration.

Use Flatpak if you want Flathub's own builds. They are reviewed, a signed
remote vouches for each app ID and the sandbox has years of use and outside
security research behind it. The
[comparison with Flatpak](flatpak-comparison.md#summary) has the details.

With nixpak, nix-bwrapper and jail.nix you choose the packages and write the
permissions. Some of them do things flatnix doesn't, such as a separate X
server per sandbox or D-Bus rules per method.
[`comparison.md`](comparison.md) goes through them row by row.

## How do I start a new system with flatnix?

Use the flake template:

```sh
nix flake init -t github:WitteShadovv/flatnix
```

It writes a `flake.nix` and a `configuration.nix` with flatnix,
xdg-desktop-portal and one sample app (gnome-calculator). You can try it as a
VM:

```sh
nix build .#nixosConfigurations.flatnix-demo.config.system.build.vm
./result/bin/run-flatnix-demo-vm
```

The comments in `flake.nix` say how to log in and what to change for a real
machine. For an existing system, follow the
[Quick start](../README.md#quick-start).

## Can I try it on one app first?

Yes. With `onlyListedApps` the module sandboxes only the apps you list:

```nix
security.flatnix = {
  enable = true;
  onlyListedApps = true;
  apps.gnome-calculator.enable = true;
};
```

All other packages [stay as they are](configuration.md#sandbox-only-some-apps) and
run unsandboxed.

You can also leave the module off and wrap one package with the library:

```nix
environment.systemPackages = [
  (flatnix.lib.wrapPackage { inherit pkgs; package = pkgs.gnome-calculator; })
];
```

You get [the sandbox but not the rest](configuration.md#using-the-library-without-the-modules):

- There is no report and no `flatnix-migrate` index.
- There is no Spawn portal. A Chromium-based browser is not wrapped, and an
  Electron app runs with Chromium's own sandbox off.
- The first launch works out the GPU and font files with `nix-store -qR`,
  because `/etc/flatnix/host.json` is missing.

With the module imported and switched off, evaluation warns about such wrappers
in `environment.systemPackages` and lists what the module would add. A wrapper made with
`config.security.flatnix.wrapPackage` gives no warning.

Replace the wrapper with the plain package when you turn the module on. The
module doesn't wrap a package twice. A wrapper with other settings is passed
through as it is, with a warning and a `CHECK` in the report
([trade-off 5.6](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping)).

## Does it work with Home Manager on another distribution?

It is meant to. CI tests the standalone module in a NixOS VM
(`vm-home-manager-standalone`). Other distributions are not in CI. You need:

- **Unprivileged user namespaces.** bwrap can't start without them.
  `flatnix doctor` checks for them. Ubuntu 23.10 and later
  restrict them through AppArmor. The best fix is an AppArmor profile that
  allows `userns` for the store `bwrap`
  ([example](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)).
  `sysctl kernel.apparmor_restrict_unprivileged_userns=0` also works but
  lifts the restriction for every program on the machine.
- **xdg-desktop-portal with a backend for your desktop.** Apps with the
  strict profile can't open files without it.
  [`flatnix doctor`](troubleshooting.md#run-flatnix-doctor-first) checks it.
- **GPU drivers in `/run/opengl-driver`.** Other distributions usually don't
  have that directory and flatnix brings no drivers of its own.

Fonts and the locale work without setup. Apps see `/usr/share/fonts`, your
own font directories, the fonts Home Manager installs and its
`LOCALE_ARCHIVE_2_27`
([Standalone Home Manager](configuration.md#standalone-home-manager)).

## Does it need flakes?

No. You can import the module from a fetched copy of the repository
([Without flakes](configuration.md#without-flakes)).

## How much slower do apps start?

About 50 to 75 ms with a warm cache and about 0.3 s with empty caches. The
first launch after a reboot can take up to a second, or longer on slow
hardware. Most of that is bwrap setting up one mount per store path.

Evaluating your system takes roughly 10 % more CPU time and memory. The
system grows by about 15 MiB plus a few dozen small derivations that build in
seconds. [`performance.md`](performance.md) says how this was measured. Set
`FLATNIX_DEBUG=1` to get timestamps for your own apps.

## What happens to my apps' existing settings when I turn it on?

They stay where they are, but the app no longer sees them. A sandboxed app
keeps its settings in `~/.var/app/<appId>` and starts empty the first time.
`flatnix-migrate` copies what you choose and shows its plan first
([From unsandboxed apps](migrating.md#from-unsandboxed-apps)).

## How is its security checked?

With the project's own tests and by comparing it with Flatpak. The README
says where [outside review](../README.md#status-and-limits) stands.

- CI checks that the seccomp filters are byte-identical to Flatpak's when
  both use the same libseccomp, on x86_64 and aarch64
  ([`seccomp/README.md`](../seccomp/README.md)). The D-Bus proxy rules are
  Flatpak's too.
- [NixOS VM tests](../tests/vm/README.md) check the sandbox from outside:
  namespaces, seccomp, store paths and the D-Bus proxy.
- The weekly app matrix checks the same for Flathub's 300 most installed
  apps, and for the next 700 once in four weeks. It also puts test files in the home directory and checks that an app
  without a grant [can't see them](app-matrix.md#6-per-app-checks).
- [`security-tradeoffs.md`](security-tradeoffs.md) lists every place where
  flatnix accepts a risk or departs from Flatpak, with a recommended setting.
- [`security-audit-scope.md`](security-audit-scope.md) and
  [`security-core.md`](security-core.md) help anyone who wants to review the
  code.

Use flatnix as an extra layer that limits what an app can reach. Don't rely
on it alone against a determined attacker. Please report vulnerabilities
[privately](../SECURITY.md#reporting-a-vulnerability).

## What does it protect against, and what not?

flatnix doesn't trust the app or anything its package ships. An app can't

- read or write host files it has no grant for
- use the network, sound, devices or D-Bus names it has no grant for
- see other processes
- read the Nix store beyond its own closure

It does not protect against
([threat model](flatpak-comparison.md#threat-model)):

- **Kernel exploits.** The sandbox shares the host's kernel, as Flatpak does.
  io_uring is allowed by default and gets around the seccomp filter's
  argument rules. `hardening.ioUring = "deny"`
  [turns it off](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring).
- **Whatever an app's grants allow.** An app with `home` can read your home
  directory.
- **X11 apps spying on each other.** Apps that also support Wayland get no X11
  by default. An app with the network can still reach the X server's abstract
  socket, as under Flatpak, unless Landlock blocks it. That needs Linux 6.12
  ([2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence),
  [1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).
  Any app with the network can reach an X server that listens on TCP, as with
  `ssh -X` ([2.2](security-tradeoffs/02-display.md#22-x11-over-tcp)).
- **A compositor without the Wayland security context,** such as GNOME's.
  Apps get the raw Wayland socket there
  ([2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).
- **Malicious code in nixpkgs itself.**
- **Programs flatnix doesn't sandbox.** Those are imperative installs, the
  built-in excludes (terminals, editors, file managers) and whatever you
  exclude ([list](flatpak-comparison.md#what-stays-unsandboxed)).
- **Packages that look like system components.** A package with a polkit
  action, a system unit, a session file or a portal backend stays unsandboxed
  by default. The package author controls that. The report flags them and
  `extraPackagesToWrap` forces one into the sandbox
  ([5.2](security-tradeoffs/05-what-stays-unsandboxed.md#52-system-components)).
- **Other programs running as your user.** They are trusted and can read an
  app's data in `~/.var/app`.

## Do Flathub's permissions fit a nixpkgs build?

Usually, since it is the same app. But they were written for Flathub's build
and flatnix applies them to a different one. If the nixpkgs build needs more,
something in the app fails and you grant what is missing. If it needs less,
it keeps the wider grant.

With nixpak you write every app's permissions yourself. flatnix starts from
Flathub's list, which
[reviewers check](https://docs.flathub.org/docs/for-app-authors/submission)
when an app is submitted. It adds two rules:

- It drops [a list of grants](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)
  that let an app run code on the host. A writable grant of a whole base
  directory (`home`, `xdg-config`, `xdg-data`, `~/.local`) still applies.
  Such an app can plant an autostart file, so the report lists it as a broad
  grant.
- A package must match its Flathub entry in two ways, for example by desktop
  file ID and program name. Broad grants need three or your
  `apps.<name>.appId`
  ([4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).
  With only two matches an app still keeps the `ssh-auth` and `gpg-agent`
  sockets and raw input devices. `ssh-auth` lets it use your SSH keys through
  the agent.

The match is not a security boundary because everything it looks at comes from
the package. A package written to pose as another app gets that app's grants
and any settings you keyed by its ID. It also gets the app's `~/.var/app`
data, which it shares
[with a real Flatpak of the same ID](security-tradeoffs/04-identity-permissions-and-data.md#45-sharing-varappid-with-a-real-flatpak-of-the-same-id).

## Can a sandboxed app still read my home directory?

Yes, if Flathub grants it `home` or `host`. That is 32 of the 80 popular apps
[we measured](confinement.md#summary). The report marks them. You can:

- set `security.flatnix.strictness = "narrowed"`. It replaces these grants
  with Documents, Downloads and the file chooser for apps that can use it
  ([Narrowing by rule](configuration.md#narrowing-by-rule-strictness--narrowed))
- [narrow one app by hand](configuration.md#narrowing-broad-grants)
- set `broadGrantsCheck = "error"` to make each broad grant
  [a build error](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants)
  until you decide

## Can a sandboxed app record from my microphone?

Yes, if it has the PulseAudio socket. Any program with that socket can record
and can control other apps' sound, as under Flatpak. The grant also includes
the sound cards in `/dev/snd`. Apps with the strict profile don't get it.

`apps.<name>.audio = "playback-only"` limits an app to playback on NixOS with
PipeWire. It also takes `/dev/snd` away, even with `--device=all`.
`--nosocket=pulseaudio` removes the sound socket, but an app with
`--device=all` can then still open the sound cards
([Audio: playback only](configuration.md#audio-playback-only),
[trade-off 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)).

## What happens when Flathub changes an app's permissions?

flatnix ships a copy of Flathub's permissions. A weekly pull request updates
it and a person reviews that ([`db/README.md`](../db/README.md)). You get the
change when you update the flatnix input. `nixos-rebuild switch` and
`home-manager switch` then print every app whose sandbox got wider or
narrower. They never stop the switch.

You can also check your configuration's pull requests with
[a baseline or a GitHub Action](updates.md#2-permission-changes-between-generations).
Evaluation warns when the copy is more than 90 days older than your nixpkgs
([Database age](updates.md#1-database-age)).

## Is my app sandboxed? How do I check?

- `flatnix report` shows what the build did with each package
  ([Reading the report](troubleshooting.md#reading-the-report)).
- `flatnix check` finds unsandboxed copies that hide a sandboxed app, for
  example from `nix profile install`
  ([Imperative installs](configuration.md#imperative-installs)).
- `flatnix info <appId> --show-permissions` prints an app's permissions. With
  `--file-access <path>` it says whether the app can read or write a path.
- `flatpak ps` lists a running app, as it would a Flatpak.

## Why is my app not sandboxed?

The report names the reason for each package. The usual ones are:

- It was started from outside the package lists, with `nix profile install`,
  `nix run`, a store path or a systemd unit's `ExecStart`
  ([Packages installed through other options](configuration.md#packages-installed-through-other-options)).
- It is a [built-in exclude](security-tradeoffs/05-what-stays-unsandboxed.md#54-built-in-excludes-and-defaultpolicy)
  such as a terminal, an editor or a file manager.
- It is a terminal program. Those need a
  [CLI sandbox](cli-sandbox.md), `security.flatnix.cli.<name>`.
- It is a [system component](security-tradeoffs/05-what-stays-unsandboxed.md#52-system-components)
  with a session file, a portal backend, a system D-Bus service, a polkit
  action or a system unit.
- It opts out with
  [`passthru.flatnixSkip`](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping).
- You set `desktopComponents = "unsandboxed"` and it is
  [a bar, a shell or similar](security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals).

`extraPackagesToWrap` sandboxes a package that the defaults leave out.

## How do I give an app access to a folder?

Use Flatpak's syntax. `:ro` makes it read-only:

```nix
security.flatnix.apps.gimp.permissions = [ "--filesystem=~/Pictures/scans:ro" ];
```

You don't need this for a single file. The app's file chooser hands it over.

If the grant is writable, the app can change files that your unsandboxed
programs use. The report marks that
([Sharing data with unsandboxed programs](configuration.md#sharing-data-with-unsandboxed-programs)).

## How do I turn it off for one app?

Either of these ([Common tasks](configuration.md#common-tasks)):

```nix
security.flatnix.apps.gimp.enable = false;   # by package name
security.flatnix.exclude = [ "gimp" ];      # names or packages
```

`passthru.flatnixSkip = true` on the package works too. It warns until
`exclude` lists the package.

## Why are my app's settings gone?

They are still on disk. A sandboxed app looks in `~/.var/app/<appId>`, not in
`~/.config` or `~/.local/share`. `flatnix-migrate` copies the settings you want
to keep ([Moving existing app data](configuration.md#moving-existing-app-data)).

## Does my GPU work? What about NVIDIA?

An app with `--device=dri` gets the same device nodes as under Flatpak,
including NVIDIA's. About 3,700 of Flathub's 4,200 apps have that grant or
`all`, and so does the strict profile. The drivers come from the host's
`/run/opengl-driver`, which is where NixOS puts the ones from
`hardware.graphics`.

CI has no real GPU. `vm-gpu` runs `eglinfo` and `vulkaninfo` with Mesa's
software renderers ([Not covered](../tests/vm/README.md#not-covered)).

The device nodes are `/dev/dri`, `/dev/udmabuf`, `/dev/mali`, `/dev/mali0`,
`/dev/umplock`, `/dev/nvidiactl`, `/dev/nvidia-modeset`, `/dev/nvidia-uvm`,
`/dev/nvidia-uvm-tools`, `/dev/kfd` and `/dev/nvidia0` to `/dev/nvidia19`.
Every app gets `/dev/ntsync` if it exists.

If your GPU doesn't work in a sandboxed app, please open a bug report with

- the output of `FLATNIX_DEBUG=1 <app> 2>&1`, without personal paths
- the output of `flatnix-run --profile <profile> --print-bwrap-args`
  ([Debugging commands](troubleshooting.md#debugging-commands))
- `ls -l /dev/dri /dev/nvidia*` on the host and your `hardware.graphics` and
  `hardware.nvidia` settings

## Do browser extensions that talk to native programs work, such as password managers?

You will probably need to add a grant or two. This is not in CI. flatnix
handles it like this:

- **Flathub grants that write native-messaging manifests are dropped.** Some
  password managers have them so that they can install their browser
  integration. The browser would run whatever is there. Bitwarden is one
  such app ([`architecture.md`](architecture.md) §5.3). For a package you
  trust, `apps.<name>.permissions` grants it back.
- **Manifests in a sandboxed package are rewritten.** If the `"path"` is one
  of the package's programs, the program runs in that app's sandbox. Other
  manifests that would start the package's programs are removed
  ([`lib/README.md`](../lib/README.md), "Other launch points").
- **A sandboxed browser can't start another flatnix app.** A native host that
  is part of the browser's own package runs in the browser's sandbox with its
  permissions. `programs.firefox.nativeMessagingHosts.packages` adds one that
  way. It then needs the socket its password manager listens on. Grant that
  path with `apps.<name>.permissions`. The report
  [marks such a grant](configuration.md#sharing-data-with-unsandboxed-programs).

Please open an issue with what you granted if you get this working, or if it
fails.

## Does it work with `programs.firefox`?

Yes. `programs.firefox` adds its package to `environment.systemPackages` and
flatnix wraps it with the permissions of Flathub's `org.mozilla.firefox`.
`autoConfig` and `nativeMessagingHosts.packages` are built into the package, so
they work in the sandbox too.

`programs.firefox.policies` needs one more line, and so do `preferences` and
`languagePacks`. The module writes them to `/etc/firefox/policies/policies.json`
but the sandbox has [its own `/etc`](flatpak-comparison.md#different-from-flatpak).
In a sandbox Firefox reads `/app/etc/firefox`, as on Flathub, so bind the
directory there:

```nix
security.flatnix.apps.firefox.extraBinds = [
  { src = "/etc/firefox"; dest = "/app/etc/firefox"; mode = "ro"; }
];
```

A bind to `/etc/firefox` has no effect because Firefox doesn't read it there.

`vm-compat` tests Firefox through `programs.firefox` with and without this
entry. `eval-programs-modules` checks a custom `programs.firefox.package` and
`programs.thunderbird`. For Firefox's own content sandbox see
[Firefox-based browsers](apps.md#firefox-based-browsers).

## Can I keep `services.flatpak` next to it?

Yes. flatnix leaves Flatpak alone. It turns off its own Spawn portal and
`flatpak` shim and warns about it. That affects Chromium, Electron and Steam.
[`migrating.md`](migrating.md#keeping-servicesflatpak-next-to-flatnix) says how
to bring Spawn back.

A Flatpak and a flatnix app with the same app ID share `~/.var/app/<appId>`.

## What about Chromium and Electron apps?

They are sandboxed and keep Chromium's own sandbox. flatnix starts them through
zypak, which runs Chromium's sandboxed processes, such as its renderers,
together in a second sandbox without network, home directory or D-Bus.
Chromium's own system-call filter applies there too
([Chromium and Electron apps](apps.md#chromium-and-electron-apps)). `vm-zypak`
checks this for chromium, element-desktop and signal-desktop.

This needs Spawn, which is off next to `services.flatpak` unless you set
`spawn.interceptFlatpakPortal`. Without Spawn, browsers stay unsandboxed and
Electron apps run with Chromium's sandbox off. The report marks both with
`CHECK`. `chromiumSandbox.browsers = "disabled"` keeps browsers in flatnix's
sandbox in that case.

## My app does not start

1. Run `flatnix doctor` in your desktop session. It checks the system and
   lists apps that recently failed, with advice
   ([Run flatnix doctor first](troubleshooting.md#run-flatnix-doctor-first)).
2. Read `journalctl -t flatnix-run`. If an app fails in its first 10 seconds,
   the launcher logs the likely cause and the setting to try. See [When an app
   fails at start](troubleshooting.md#when-an-app-fails-at-start).
3. Check the common causes:
   - Unprivileged user namespaces are off, as on
     [Ubuntu 23.10 and later](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces).
   - The app needs X11. Set
     [`apps.<name>.x11 = "flatpak"`](apps.md#apps-that-need-x11).
   - The app needs Spawn, as Steam does. Set
     [`apps.<name>.spawn`](configuration.md#the-spawn-portal).
   - The nixpkgs package [fails without flatnix too](apps.md#when-the-nixpkgs-package-itself-fails).
4. Set `apps.<name>.enable = false` to see whether the sandbox is the cause.

## My app starts, but cannot open files, play sound or reach the network

Look it up in the report. `CHECK: unknown app sandboxed with the strict profile`
means that flatnix found no Flathub entry for it. Set `apps.<name>.appId` if it
has a Flathub ID.

Otherwise add what is missing to `apps.<name>.permissions`, one at a time. Try
`--share=network`, `--socket=pulseaudio` or `--filesystem=<dir>`.
[When an app misbehaves](troubleshooting.md#when-an-app-misbehaves) maps
symptoms to grants. `FLATNIX_AUDIT=1` lists what an app was refused
([Audit mode](troubleshooting.md#audit-mode)).

A file you name on the command line is not passed on. Open it from the file
manager or the app's file chooser. If the file chooser doesn't open, run
`flatnix doctor`.

## How do I report a bug or a wrong app match?

- For a wrong Flathub match or a package that shouldn't be wrapped, use the
  [wrong app match or permissions
  template](../.github/ISSUE_TEMPLATE/app_profile.md). Include the app's line
  from the report.
- For anything else, use the
  [bug report template](../.github/ISSUE_TEMPLATE/bug_report.md) with the
  output of `flatnix doctor` and `FLATNIX_DEBUG=1 <app> 2>&1`. Remove personal
  paths first.
- If an app can get more than its profile grants, report it
  [privately](../SECURITY.md#reporting-a-vulnerability).

It also helps to hear that an app works, above all on a desktop or GPU that CI
doesn't cover.
