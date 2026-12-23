# flatnix documentation

A map of the documentation, in the order most readers need it. Installation
and trying it in a VM are in the [README](../README.md).

## Start here

- [README](../README.md): what flatnix is, who it is for, its status and
  limits, a demo, trying it in a VM, requirements and installation. `nix flake init -t github:WitteShadovv/flatnix` gives a
  new NixOS system with flatnix, the portals and one sample app.
- [`first-hour.md`](first-hour.md): one page from installing to undoing:
  the report, `flatnix doctor`, the three most common fixes (a missing
  permission, X11, empty settings) and moving app data.
- [`faq.md`](faq.md): the project's status, which desktops and apps have
  been tested, what the sandbox protects against and what not, and short
  answers about GPUs, Home Manager on other distributions, browsers,
  Flatpak next to flatnix, start-up time and common problems.
- [`migrating.md`](migrating.md): moving from unsandboxed apps, nixpak,
  nix-bwrapper, firejail or Flatpak, and undoing flatnix.

## Configure

- [`configuration.md`](configuration.md): every option, per-app
  overrides and the permission syntax; giving an app access to a folder;
  packages installed through other options; the Spawn portal; Home
  Manager; configurations without flakes; the binary cache and when it
  hits; moving existing app data; sharing data with
  unsandboxed programs; the library without the modules.
- [`apps.md`](apps.md): the kinds of app that need a decision from you:
  Firefox-based browsers, Chromium and Electron apps, Steam and
  gamescope, `buildFHSEnv` packages, 32-bit programs, apps that need X11.
- [`desktop-integration.md`](desktop-integration.md): background apps,
  autostart, app-installed launchers, the `flatpak` shim, and theming.
- [`cli-sandbox.md`](cli-sandbox.md): sandboxes for command-line tools and
  coding agents. Its first part is for users; the rest is the design. The
  project stays writable: files the host runs by itself are read-only when
  present, and the launcher reports at exit the ones that appeared during
  the session. Review them before you run git on the host
  ([trade-off 8.1](security-tradeoffs/08-cli-sandboxes.md#81-the-project-is-writable-protecthostexecuted)).
- [`updates.md`](updates.md): the Flathub database's age, permission
  changes between generations, end-of-life and renamed apps, and rolling
  back an update.

## When something does not work

- [`troubleshooting.md`](troubleshooting.md): common symptoms and their
  fixes, every line of the report, debugging commands, effective
  permissions and exit codes.
- [`compatibility.md`](compatibility.md): the platforms and NixOS
  releases CI tests, and apps known to work, with known issues and the
  evidence.
- [`tested-apps.md`](tested-apps.md): Flathub's 100 most installed apps,
  each with a plain verdict (starts, starts with warnings, known issue, not
  sandboxed, not tested) and what its warnings mean; generated from the app matrix.
- [`app-matrix-results.md`](app-matrix-results.md): the latest full run of
  the app matrix over Flathub's 100 most installed apps, with the cause of
  each failure.

## Security

- [`confinement.md`](confinement.md): how much of the host the 100 most
  installed Flathub apps reach under flatnix: network, home and host
  files, sockets, devices, bus names and the report's marks, counted from
  their generated profiles.
- [`flatpak-comparison.md`](flatpak-comparison.md): the threat model,
  what stays unsandboxed, the known gaps, and flatnix compared with
  Flatpak feature by feature.
- [`security-tradeoffs.md`](security-tradeoffs.md): every security
  trade-off, with its default, who it affects and a recommended
  configuration. The index links to one page per section:
  [kernel surface](security-tradeoffs/01-kernel-surface.md),
  [display](security-tradeoffs/02-display.md),
  [portals and process creation](security-tradeoffs/03-portals-and-process-creation.md),
  [identity, permissions and data](security-tradeoffs/04-identity-permissions-and-data.md),
  [what stays unsandboxed](security-tradeoffs/05-what-stays-unsandboxed.md),
  [host exposure](security-tradeoffs/06-host-exposure.md),
  [FHS mode and Steam](security-tradeoffs/07-fhs-mode-and-steam.md),
  [CLI sandboxes](security-tradeoffs/08-cli-sandboxes.md) and
  [smaller trade-offs](security-tradeoffs/09-smaller-trade-offs.md).
- [`security-audit-scope.md`](security-audit-scope.md): for an outside
  security auditor: the threat model, the scope, the entry points of
  untrusted input, how to build and test, and the known open items.
- [`security-core.md`](security-core.md): the files that decide what a
  sandboxed app can reach, their invariants and their size.
- [`comparison.md`](comparison.md): flatnix next to no sandbox, nixpak,
  nix-bwrapper, jail.nix, firejail and Flatpak: features, threat model,
  maintenance cost, and where the others are stronger.
- [`cves.md`](cves.md): `flatnix cves`, an opt-in command that lists
  known vulnerabilities in each app's package closure next to its broad
  grants, and what such a list can and cannot tell.

## Design and internals

For contributors, and for readers who want to know how a feature works.

- [`architecture.md`](architecture.md): how it works in three steps
  (evaluation, build, launch), the design of every component, the
  invariants and the parity table with Flatpak.
- [`interfaces.md`](interfaces.md): names, command lines, file layouts and
  option types shared between the components.
- [`profile-schema.md`](profile-schema.md): the profile format.
- [`spawn.md`](spawn.md): the Spawn portal, sub-sandboxes, zypak and FHS
  apps.
- [`wayland-only.md`](wayland-only.md): the X11 policy and Landlock IPC
  scoping.
- [`performance.md`](performance.md): what flatnix costs in evaluation,
  builds, closure size, launch time and memory, and how to measure it.
- [`roadmap-v2.md`](roadmap-v2.md): the `flatpak` shim, portals that write
  `flatpak run`, and runtime overrides.
- [`app-matrix.md`](app-matrix.md): the app matrix, which tests whether
  Flathub's most installed apps start under flatnix: its checks,
  verdicts, data formats, CI and what a PASS means.
- [`media/`](media/README.md): the demo files the README and the docs
  show, and how each is made.
- [`examples/`](examples/): example profiles, which the `profile-schema`
  check validates against the schema, and an example `host.json`.

Elsewhere in the repository:

- [`lib/README.md`](../lib/README.md): the Nix library and its arguments.
- [`db/README.md`](../db/README.md): the Flathub database and how to
  refresh it.
- [`seccomp/README.md`](../seccomp/README.md): the seccomp filters.
- [`tests/vm/README.md`](../tests/vm/README.md): the VM tests and what they
  do not cover.
- [`tests/probe/README.md`](../tests/probe/README.md): the differential
  probe.
- [`tests/apps/README.md`](../tests/apps/README.md): the app matrix's
  files, self-test and unit tests.
- [`TODO.md`](../TODO.md): open work.
- [`CONTRIBUTING.md`](../CONTRIBUTING.md): development and checks, and
  the code derived from Flatpak and its licence.
- [`releasing.md`](releasing.md): release branches, tags, the changelog,
  what CI must pass, option deprecations and the reproducibility check.
