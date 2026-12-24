# Frequently asked questions

flatnix is a NixOS (and Home Manager) module that runs each GUI app you
install from nixpkgs in its own bubblewrap sandbox, with the permissions
Flathub gives the same app. This page has short answers to the questions
people ask before and just after they install it, with links to the full
explanation.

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

- [Has it been audited? Is it safe?](#has-it-been-audited-is-it-safe)
- [What does it protect against, and what not?](#what-does-it-protect-against-and-what-not)
- [Is it wrong to give a nixpkgs build Flathub's permissions?](#is-it-wrong-to-give-a-nixpkgs-build-flathubs-permissions)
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

It is at version 0.3, experimental, and has had no
outside security review. The first release, 0.1.0, was in December 2026,
and 0.1 to 0.3 came within a few days of each other ([README](../README.md#status-and-limits)). Its code,
tests and documentation were written mostly by LLM coding agents, directed, reviewed and tested by one maintainer. Read
it as you would any young security tool with a single maintainer: the tests
and the trade-off pages say what is checked, and nothing more is claimed
([Has it been audited?](#has-it-been-audited-is-it-safe)). Until 1.0 a
minor release may still change options and defaults
([releasing.md 1.1](releasing.md#11-version-numbers)), and only the latest
commit of `main` gets fixes ([`SECURITY.md`](../SECURITY.md#supported-versions)).

CI runs the NixOS VM tests on `x86_64-linux`, for nixos-unstable and
nixos-26.11; `aarch64-linux` is built but has not run on
hardware ([Platforms](compatibility.md#platforms-and-nixos-releases)). The
tests run in a headless sway session without a real GPU, so real GPUs,
NVIDIA, real PulseAudio and other desktops are untested
([Known gaps](flatpak-comparison.md#known-gaps)).

If you try it, read the report after the first rebuild, and keep
`apps.<name>.enable = false` and `security.flatnix.enable = false` in mind
as ways back: turning it off deletes nothing
([Undoing flatnix](migrating.md#undoing-flatnix)).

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
| Hyprland, niri, labwc, river and other compositors besides sway | Untested. They offer the Wayland security context, as sway does ([Firefox-based browsers](apps.md#firefox-based-browsers), "Wayland"); which privileged globals (screen capture, virtual input) each hides from sandboxed apps is its own choice and is checked only for sway (`vm-wayland`) | `xdg.portal` with a backend, as for sway |
| GNOME (Mutter) | Untested | Nothing beyond `security.flatnix.enable`: GNOME sets up the portal. Mutter has no Wayland security context, so apps get the raw Wayland socket and `flatnix doctor` warns ([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)). Keep `wayland.securityContext` at `"auto"` |
| KDE Plasma (KWin) | Untested. KWin offers the security context; which globals it hides from sandboxed apps is not tested | Nothing beyond `security.flatnix.enable`: Plasma sets up the portal |
| Firefox | VM-tested, headless (`vm-userns`, `vm-compat`) | Nothing. For `programs.firefox.policies`, one `extraBinds` entry ([below](#does-it-work-with-programsfirefox)). By default Gecko's own content sandbox runs without its user namespace and `chroot`, as on Flathub; `apps.firefox.allowUserNamespaces` brings them back at a cost ([Gecko's content sandbox](apps.md#geckos-content-sandbox), [trade-off 1.1](security-tradeoffs/01-kernel-surface.md#11-appsnameallowusernamespaces)) |
| Chromium and Electron apps | VM-tested with a window, without GPU (`vm-zypak`, `vm-electron`) | Nothing, as long as Spawn is available (the default). Electron older than 38 needs its own Wayland flag or `apps.<name>.x11 = "flatpak"` ([Known issues by kind](compatibility.md#known-issues-by-kind)) |
| Steam, Proton | Partly: `vm-steam-fhs` tests only the offline bootstrap; no login, no games, no Proton | `apps.steam.spawn = "all"` and `apps.steam.x11 = "flatpak"` ([Steam](apps.md#steam)); next to `services.flatpak` also `spawn.interceptFlatpakPortal = true`. `spawn = "all"` lets Steam start copies of itself with settings it chooses ([trade-off 3.3](security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam)) |
| Apps that need X11 but whose X11 use the build cannot detect (Java, Tk, the Steam client) | Known issue under the default X11 policy | `apps.<name>.x11 = "flatpak"` ([Apps that need X11](apps.md#apps-that-need-x11)) |
| NVIDIA | Untested: only Mesa's software renderers are tested ([below](#does-my-gpu-work-what-about-nvidia)) | Nothing known; the device nodes and `/run/opengl-driver` are bound as for any GPU |
| Ubuntu 23.10 and later (standalone Home Manager) | Untested; AppArmor restricts user namespaces, and no app starts until they are allowed | An AppArmor profile for the store `bwrap` (recommended; trade-off 1.4 has an example), or, as a fallback, the sysctl that lifts the restriction for every program ([trade-off 1.4](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)) |

GNOME is untested, and its compositor offers no
Wayland security context, so on GNOME every app talks to the compositor
with the same rights as an unsandboxed one
([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).
Spawn, in the table, is the portal through which a sandboxed app starts
new sandboxed processes ([`spawn.md`](spawn.md)).

If your setup works or fails, an issue saying so helps the next reader
([`compatibility.md`](compatibility.md) lists apps by status).

## Which apps have been tested?

Two lists:

- [`tested-apps.md`](tested-apps.md): each of Flathub's 100 most installed
  apps, with what the app matrix recorded for it (starts, starts with
  warnings, known issue, not sandboxed by default, fails without flatnix
  too, not tested) and what a warning means. "Starts"
  means the app showed a window that is not blank and stayed up for 10 s
  in a VM while the sandbox checks held; it does not mean every feature
  works ([What "starts" means](tested-apps.md#tested-apps), and the matrix's
  [definition](app-matrix.md#2-what-a-pass-means)).
- [`compatibility.md`](compatibility.md): apps checked by hand or by a VM
  test, with notes and the settings some of them need.

An app that is on neither list may work fine; it has just not been
checked.

## Why not just use Flatpak, or nixpak?

Use Flatpak if you want Flathub's own builds: its app identity is bound to
a signed remote, its builds are reviewed, and it has years of field use
and outside security research. flatnix is for apps you install from
nixpkgs and want to keep installing that way, declaratively, with the
same kind of sandbox. It applies Flathub's permissions to those builds
automatically, so most apps matched on Flathub need no per-app
configuration; some need one setting ([Will it work for me?](#will-it-work-for-me))
([Summary](flatpak-comparison.md#summary) of the Flatpak comparison).

nixpak, nix-bwrapper and jail.nix sandbox exactly the packages you
configure, with permissions you write. Some do things flatnix does not:
a separate X server per sandbox, a network stack of its own, per-method
D-Bus rules. [`comparison.md`](comparison.md) compares them row by row,
with sources, including where they are stronger.

## How do I start a new system with flatnix?

Use the flake template:

```sh
nix flake init -t github:WitteShadovv/flatnix
```

It writes a `flake.nix` and a `configuration.nix` for a NixOS system with
flatnix, xdg-desktop-portal and one sample app (gnome-calculator). Try it
as a VM:

```sh
nix build .#nixosConfigurations.flatnix-demo.config.system.build.vm
./result/bin/run-flatnix-demo-vm
```

The comments in its `flake.nix` say how to log in and how to adapt it to
a real machine (the platform, the file systems and the boot loader). For
an existing system, follow the [Quick start](../README.md#quick-start).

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

## Does it work with Home Manager on another distribution?

It should, but only the standalone Home Manager module on a NixOS VM is
tested (`vm-home-manager-standalone`). What it needs:

- **Unprivileged user namespaces.** bwrap cannot start without them. On
  NixOS the module checks this; elsewhere run `flatnix doctor`, which
  tests it.
  Ubuntu 23.10 and later restrict them through AppArmor. The recommended
  way is an AppArmor profile that allows `userns` for the store `bwrap`;
  [trade-off 1.4](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)
  has an example. The fallback,
  `sysctl kernel.apparmor_restrict_unprivileged_userns=0`, lifts the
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

## Does it need flakes?

No. A configuration without flakes can import the module from a fetched
copy of the repository ([Without flakes](configuration.md#without-flakes)).

## How much slower do apps start?

With a warm cache, about 50 to 75 ms more than running the program
directly; with empty caches, about 0.3 s more; the first launch after a
reboot can take up to under a second, and on real hardware it can be
slower. Most of it is bwrap setting up one
mount per store path. Evaluating a system with flatnix costs roughly 10 %
more CPU time and memory than without it, and adds about 15 MiB to the
system closure plus a few dozen small derivations built in seconds.
`FLATNIX_DEBUG=1` prints millisecond timestamps if you want to measure
your own apps. [`performance.md`](performance.md) has the numbers, how
they were measured, and how to rerun them.

## What happens to my apps' existing settings when I turn it on?

Nothing is moved or deleted, but each sandboxed app keeps its settings in
`~/.var/app/<appId>` and starts empty the first time: what it wrote to
`~/.config` is still there, it just no longer sees it. `flatnix-migrate`
copies the parts you choose, after showing its plan
([From unsandboxed apps](migrating.md#from-unsandboxed-apps)).

## Has it been audited? Is it safe?

No outside security review has been done. What exists instead:

- The sandbox mechanics follow Flatpak's: the seccomp filters are
  byte-identical to Flatpak's when both use the same libseccomp, checked
  in CI on x86_64 and aarch64 ([`seccomp/README.md`](../seccomp/README.md)),
  and the D-Bus proxy rules
  are Flatpak's ([Summary](flatpak-comparison.md#summary)).
- Every place where flatnix accepts a risk or departs from Flatpak is in
  [`security-tradeoffs.md`](security-tradeoffs.md), with its default, a
  recommended setting and the tests behind it.
- [`security-audit-scope.md`](security-audit-scope.md) is written for an
  outside auditor, and [`security-core.md`](security-core.md) names the
  code that decides what an app can reach.
- NixOS VM tests check the sandbox from outside: namespaces, seccomp,
  store paths, the D-Bus proxy ([`tests/vm/README.md`](../tests/vm/README.md)).
  The weekly app matrix checks the same for each of Flathub's 100 most
  installed apps, and that canary files in the home directory are hidden
  unless a grant covers them ([app-matrix.md §6](app-matrix.md#6-per-app-checks)).

Tests the project writes for itself are not an outside review. Treat flatnix as a
layer that narrows an app's access to your files, buses and network
compared with running it directly, not as a boundary against a
determined attacker. How much it narrows depends on the app's Flathub
permissions: of Flathub's 100 most installed apps, about 85 % keep the
network and 32 of the 80 measured can read the home folder
([`confinement.md`](confinement.md)). To report a vulnerability, follow
[`SECURITY.md`](../SECURITY.md#reporting-a-vulnerability), not a public
issue.

## What does it protect against, and what not?

The app, and everything its package ships, is untrusted. flatnix stops it
from reading or writing host files it has no grant for, from using the
network, sound, devices or D-Bus names it has no grant for, from seeing
other processes, and from reading the store beyond its own closure.

It does not protect against
([Threat model](flatpak-comparison.md#threat-model)):

- kernel exploits: the sandbox shares the host's kernel, as Flatpak does.
  io_uring is allowed by default, as under Flatpak, and passes the seccomp
  filter's argument rules; `hardening.ioUring = "deny"` refuses it
  ([trade-off 1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring));
- what an app's grants allow: an app with `home` can read your home
  directory, an app with X11 can read other X11 apps' input. Apps that
  also speak Wayland get no X11 by default, but for an app with the
  network that holds only where Landlock scopes abstract sockets (Linux
  6.12 or later, Landlock in `lsm=`); otherwise it can reach the X server's
  abstract socket, as under Flatpak
  ([trade-off 2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence),
  [1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).
  This covers the X server's Unix sockets only: an X server that listens
  on TCP, as with `ssh -X` forwarding, is reachable by any app with the
  network ([trade-off 2.2](security-tradeoffs/02-display.md#22-x11-over-tcp));
- a compositor without the Wayland security context (GNOME): there the app
  gets the raw Wayland socket
  ([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket));
- malicious code in nixpkgs itself;
- programs flatnix does not sandbox: imperative installs, the built-in
  excludes (terminals, editors, file managers), desktop components you
  exclude ([What stays unsandboxed](flatpak-comparison.md#what-stays-unsandboxed));
- packages that ship a system-component file (a polkit action, a system
  unit, a session file, a portal backend): they stay unsandboxed by
  default, and the package author controls that signal, so a package can
  ship such a file to stay unsandboxed. The report flags them;
  `extraPackagesToWrap` forces one into the sandbox
  ([trade-off 5.2](security-tradeoffs/05-what-stays-unsandboxed.md#52-system-components));
- other processes running as your user: they are trusted, and an
  unsandboxed program can still read the app's data in `~/.var/app`.

## Is it wrong to give a nixpkgs build Flathub's permissions?

It is a real weakness, and the docs say so: Flathub's permissions were
written for Flathub's build of the app, and a different binary, the
nixpkgs build, runs with them ([Summary](flatpak-comparison.md#summary)).
An app whose nixpkgs build needs more than its Flathub build fails, and
you grant what is missing. An app whose nixpkgs build needs less keeps
the wider grant.

The alternative is to write every app's permissions yourself, as nixpak
and the other wrappers do. flatnix's bet is that Flathub's list, which
Flathub's reviewers check when an app is submitted
([Flathub submission docs](https://docs.flathub.org/docs/for-app-authors/submission)),
is a better default than none. Two rules
apply on top:

- a listed set of grants that run code on the host is not taken from
  Flathub ([trade-off 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
  A writable grant of a whole base directory (`home`, `xdg-config`,
  `xdg-data`, `~/.local`) is still applied and
  can still plant code that the host runs, such as an autostart file; the
  report lists it as a broad grant;
- the match between a package and a Flathub app needs two signals from
  the package, and its broad grants need three or your `apps.<name>.appId`
  ([trade-off 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).
  An app Flathub does not know gets the strict profile: a window and the
  GPU, nothing else.

The match is not a security boundary. All its signals come from the
package, so a package written to pose as an app can claim that app's ID
and get its grants, its `~/.var/app` data (shared with a real Flatpak of
the same ID) and any settings you keyed by that ID
([trade-off 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it),
[4.5](security-tradeoffs/04-identity-permissions-and-data.md#45-sharing-varappid-with-a-real-flatpak-of-the-same-id)).
An unconfirmed match loses only the broad grants: it still keeps, for
example, the `ssh-auth` socket (which lets it use your SSH keys through
the agent), `gpg-agent` or raw input devices when its Flathub entry asks
for them.

## Can a sandboxed app still read my home directory?

If its Flathub entry grants `home` or `host`, yes, as under Flatpak. In
the app matrix that is 32 of the 80 of Flathub's 100 most installed apps
that could be measured
([`confinement.md`](confinement.md#summary)). The report marks such grants,
and you can:

- set `security.flatnix.strictness = "narrowed"`, which replaces `home`,
  `host` and `host-root` with the Documents and Downloads folders and the
  file chooser for apps that can use it
  ([Narrowing by rule](configuration.md#narrowing-by-rule-strictness--narrowed));
- narrow one app by hand ([Narrowing broad grants](configuration.md#narrowing-broad-grants));
- make each broad grant a build error until you decide, with
  `broadGrantsCheck = "error"`
  ([trade-off 4.2](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants)).

## Can a sandboxed app record from my microphone?

If its profile grants the PulseAudio socket, yes: any client of that
socket can record from every source and control other apps' sound, as
under Flatpak, and the grant also binds `/dev/snd`, the sound cards'
capture devices included. Apps on the strict profile do not get the socket.
`apps.<name>.audio = "playback-only"` limits an app to playback (NixOS
with PipeWire): it gets a playback-only server's socket and no
`/dev/snd`, also under `--device=all` (`launcher/src/run/sockets.rs`), and `--nosocket=pulseaudio` takes sound away
([trade-off 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket);
[Audio: playback only](configuration.md#audio-playback-only)).

## What happens when Flathub changes an app's permissions?

The database of Flathub's permissions is vendored in the repository and
refreshed by a weekly pull request that is reviewed before it is merged
([`db/README.md`](../db/README.md)). You get the change when you update
the flatnix input. On `nixos-rebuild switch` or `home-manager switch`,
activation prints every app whose sandbox widened or narrowed; it never
stops the switch. A baseline check and a GitHub Action for your
configuration's pull requests are optional
([Permission changes between generations](updates.md#2-permission-changes-between-generations)).
Evaluation warns when the database is more than 90 days older than your
nixpkgs ([Database age](updates.md#1-database-age)).

## Is my app sandboxed? How do I check?

- `flatnix report` prints what the build did with each package: wrapped
  with which profile, passed through and why, and `CHECK` lines for what
  needs a look ([Reading the report](troubleshooting.md#reading-the-report)).
- `flatnix check` lists unsandboxed copies of sandboxed apps that come
  first on your `PATH`, in `XDG_DATA_DIRS` or among the session D-Bus
  services, for example from `nix profile install`
  ([Imperative installs](configuration.md#imperative-installs)).
- `flatnix info <appId> --show-permissions` prints an app's effective
  permissions, and `flatnix info <appId> --file-access <path>` says
  whether a path is hidden, read-only or read-write for it
  ([Debugging commands](troubleshooting.md#debugging-commands)).
- A running app is listed by `flatpak ps`, as a Flatpak would be.

## Why is my app not sandboxed?

The usual reasons ([What stays unsandboxed](flatpak-comparison.md#what-stays-unsandboxed)):

- it was installed or started outside the declarative package lists:
  `nix profile install`, `nix run`, a raw store path, or a systemd unit's
  `ExecStart` ([Packages installed through other options](configuration.md#packages-installed-through-other-options));
- it is on the built-in exclude list: terminals, editors and IDEs, file
  managers and similar tools that need the host
  ([trade-off 5.4](security-tradeoffs/05-what-stays-unsandboxed.md#54-built-in-excludes-and-defaultpolicy));
- it is a terminal program: those are left alone unless you add a CLI
  sandbox, `security.flatnix.cli.<name>` ([`cli-sandbox.md`](cli-sandbox.md));
- the package is a system component: it ships a session file, a portal
  backend, a system D-Bus service, a polkit action or a system unit
  ([trade-off 5.2](security-tradeoffs/05-what-stays-unsandboxed.md#52-system-components)),
  or it opts out with `passthru.flatnixSkip`
  ([trade-off 5.6](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping));
  desktop components such as bars and shells are sandboxed unless you set
  `desktopComponents = "unsandboxed"`
  ([trade-off 5.1](security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals)).

The report names the reason for each package it did not wrap.
`extraPackagesToWrap` sandboxes a package the defaults leave out.

## How do I give an app access to a folder?

Grant it in Flatpak's syntax; `:ro` makes it read-only
([Common tasks](configuration.md#common-tasks)):

```nix
security.flatnix.apps.gimp.permissions = [ "--filesystem=~/Pictures/scans:ro" ];
```

A writable grant into your home directory lets the app change files that
unsandboxed programs use, so the report marks it
([Sharing data with unsandboxed programs](configuration.md#sharing-data-with-unsandboxed-programs)).
For a single file, the app's file chooser hands it over through the
document portal without any grant.

## How do I turn it off for one app?

Any of these ([Common tasks](configuration.md#common-tasks)):

```nix
security.flatnix.apps.gimp.enable = false;   # by package name
security.flatnix.exclude = [ "gimp" ];      # names or packages
```

or `passthru.flatnixSkip = true` on the package, which also warns until
`exclude` lists the package. The report then lists the app as not wrapped. Turning an app off is also the first step to find out
whether the sandbox causes a problem ([Debugging commands](troubleshooting.md#debugging-commands)).

## Why are my app's settings gone?

A sandboxed app keeps its data in `~/.var/app/<appId>`, as under Flatpak,
not in `~/.config` or `~/.local/share`. What it saved before is still on
disk, but the app no longer sees it. `flatnix-migrate` copies the
settings you want to keep
([Moving existing app data](configuration.md#moving-existing-app-data)).

## Does my GPU work? What about NVIDIA?

An app with `--device=dri` (about 3,700 of the about 4,200 Flathub apps in
the vendored database have it or `all`, and so does the strict profile) gets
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

## My app does not start

1. Run `flatnix doctor` in your desktop session. It checks user
   namespaces, the portal and its backend, the Wayland security context
   and more, and lists the apps that failed to start recently with the
   launcher's advice ([Run flatnix doctor first](troubleshooting.md#run-flatnix-doctor-first)).
2. Read `journalctl -t flatnix-run`. For an app that ends within 10 s of
   its start with a non-zero exit status or a crash signal, the launcher prints the likely cause and the setting to try
   ([When an app fails at start](troubleshooting.md#when-an-app-fails-at-start)).
3. Common causes: unprivileged user namespaces are off (Ubuntu 23.10 and
   later restrict them,
   [trade-off 1.4](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces));
   the app needs X11 and gets none under the default X11 policy
   (`apps.<name>.x11 = "flatpak"`, [Apps that need X11](apps.md#apps-that-need-x11));
   it needs Spawn, as Steam does (`apps.<name>.spawn`,
   [The Spawn portal](configuration.md#the-spawn-portal)); or its nixpkgs
   package fails without flatnix too
   ([When the nixpkgs package itself fails](apps.md#when-the-nixpkgs-package-itself-fails)).
4. `apps.<name>.enable = false` tells you whether the sandbox is the cause.

## My app starts, but cannot open files, play sound or reach the network

It has the permissions of its Flathub entry, or the strict profile if
flatnix did not match it to Flathub. The report then says `CHECK: unknown
app sandboxed with the strict profile`: set `apps.<name>.appId` to its
Flathub ID if it has one. Otherwise grant what is missing, one at a time,
with `apps.<name>.permissions`: `--share=network`, `--socket=pulseaudio`,
`--filesystem=<dir>`. A file named on the command line is not forwarded;
open it through the desktop entry or the file chooser. If the file
chooser does not open, `flatnix doctor` checks the portal and its backend.
[When an app misbehaves](troubleshooting.md#when-an-app-misbehaves) has the
table of symptoms and fixes, and audit mode (`FLATNIX_AUDIT=1`) lists
what an app was refused ([Audit mode](troubleshooting.md#audit-mode)).

## How do I report a bug or a wrong app match?

- A wrong Flathub match, the strict profile for an app Flathub has, or a
  package that should not be wrapped: the
  [wrong app match or permissions template](../.github/ISSUE_TEMPLATE/app_profile.md).
  Include the app's line from the report.
- Anything else: the [bug report template](../.github/ISSUE_TEMPLATE/bug_report.md),
  with the output of `flatnix doctor` and `FLATNIX_DEBUG=1 <app> 2>&1`
  (remove personal paths first).
- A way for an app to get more than its profile grants: privately, as
  [`SECURITY.md`](../SECURITY.md#reporting-a-vulnerability) describes.

An issue that says an app works on your setup is useful too: most
desktops and GPUs are untested.
