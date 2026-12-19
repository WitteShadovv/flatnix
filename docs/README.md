# flatnix documentation

Start with the [README](../README.md) for installation and a quick start.

## Using flatnix

- [`configuration.md`](configuration.md): every option, per-app overrides,
  permission syntax, packages installed through other options, the Spawn
  portal, moving existing app data, sharing data with unsandboxed programs,
  and the library without the modules.
- [`apps.md`](apps.md): Firefox-based browsers, Chromium and Electron apps,
  Steam and gamescope, `buildFHSEnv` packages, apps that need X11.
- [`desktop-integration.md`](desktop-integration.md): background apps,
  autostart, launchers, the `flatpak` shim, and theming.
- [`cli-sandbox.md`](cli-sandbox.md): sandboxes for command-line tools and
  coding agents, with their design.
- [`troubleshooting.md`](troubleshooting.md): reading the report, debugging
  commands, exit codes, effective permissions.
- [`updates.md`](updates.md): the Flathub database's age, permission
  changes between generations, end-of-life and renamed apps.
- [`compatibility.md`](compatibility.md): apps known to work, with known
  issues and the evidence.
- [`faq.md`](faq.md): common questions about GPUs, Home Manager, browsers
  and start-up time.
- [`migrating.md`](migrating.md): moving from unsandboxed apps, nixpak,
  nix-bwrapper, firejail or Flatpak.

## Security and comparisons

- [`flatpak-comparison.md`](flatpak-comparison.md): the threat model, and
  flatnix compared with Flatpak feature by feature.
- [`security-tradeoffs.md`](security-tradeoffs.md): every security
  trade-off, with its default, who it affects and a recommended
  configuration.
- [`comparison.md`](comparison.md): flatnix next to nixpak, nix-bwrapper,
  jail.nix, firejail and Flatpak.

## Design and internals

- [`architecture.md`](architecture.md): the design of every component, the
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
  Flathub's most installed apps start and run under flatnix: its checks,
  verdicts, data formats, CI and what a PASS means.
- [`app-matrix-results.md`](app-matrix-results.md): the latest full run
  of the app matrix, with the cause of each failure.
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
- [`CONTRIBUTING.md`](../CONTRIBUTING.md): development and checks.
