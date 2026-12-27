# flatnix documentation

The [README](../README.md) shows how to try flatnix in a VM and how to install
it.

## Start here

- [`first-hour.md`](first-hour.md) takes you from installing to undoing. It
  covers the report, the most common fixes and moving app data.
- [`faq.md`](faq.md) has short answers about desktops, apps, security and
  common problems.
- [`migrating.md`](migrating.md) is for switching from unsandboxed apps,
  nixpak, nix-bwrapper, firejail or Flatpak.
- [`examples/`](../examples/README.md) has small configurations to copy from.

## Configure

- [`configuration.md`](configuration.md) has every option, the permission
  syntax, Home Manager and the binary cache.
- [`apps.md`](apps.md) covers the apps that need a decision from you:
  browsers, Electron apps, Steam, `buildFHSEnv` packages and X11 apps.
- [`desktop-integration.md`](desktop-integration.md) covers background apps,
  autostart, the `flatpak` shim and theming.
- [`cli-sandbox.md`](cli-sandbox.md) is about sandboxes for command-line tools
  and coding agents. The project directory stays writable there. Review files
  the session added before you run git on the host
  ([trade-off 8.1](security-tradeoffs/08-cli-sandboxes.md#81-the-project-is-writable-protecthostexecuted)).
- [`updates.md`](updates.md) explains permission changes, renamed apps and
  rolling back.

## When something does not work

- [`troubleshooting.md`](troubleshooting.md) lists symptoms and fixes, every
  line of the report and the debugging commands.
- [`tested-apps.md`](tested-apps.md) says for each of Flathub's 100 most
  installed apps whether it starts. It is generated from the app matrix.
- [`compatibility.md`](compatibility.md) lists supported platforms, checked
  apps and known issues.
- [`app-matrix-results.md`](app-matrix-results.md) has the last recorded full
  run of the app matrix with the cause of each failure.

## Security

- [`flatpak-comparison.md`](flatpak-comparison.md) has the threat model, what
  stays unsandboxed, the known gaps and a comparison with Flatpak by feature.
- [`security-tradeoffs.md`](security-tradeoffs.md) lists every trade-off with
  its default and a recommended setting.
- [`confinement.md`](confinement.md) counts what the 100 most installed
  Flathub apps can reach under flatnix.
- [`comparison.md`](comparison.md) compares flatnix with nixpak, nix-bwrapper,
  jail.nix, firejail, Flatpak and others.
- [`cves.md`](cves.md) explains `flatnix cves`, which lists known
  vulnerabilities in each app's packages.
- [`security-audit-scope.md`](security-audit-scope.md) is written for an
  outside security auditor.
- [`security-core.md`](security-core.md) names the code that decides what an
  app can reach.

## Design and internals

- [`architecture.md`](architecture.md) describes every component and how a
  sandbox is built.
- [`interfaces.md`](interfaces.md) has the names, command lines and file
  layouts the components share.
- [`profile-schema.md`](profile-schema.md) is the profile format.
- [`spawn.md`](spawn.md) covers the Spawn portal, zypak and FHS apps.
- [`wayland-only.md`](wayland-only.md) covers the X11 policy and Landlock.
- [`performance.md`](performance.md) has the costs and how to measure them.
- [`roadmap-v2.md`](roadmap-v2.md) is the design of the `flatpak` shim, the
  portals and runtime overrides.
- [`app-matrix.md`](app-matrix.md) explains how the app matrix works.
- [`media/`](media/README.md) has the logo and demo files.
- [`examples/`](examples/) has example profiles and a `host.json`.

In the rest of the repository:

- [`CONTRIBUTING.md`](../CONTRIBUTING.md) and [`TODO.md`](../TODO.md)
- [`releasing.md`](releasing.md)
- [`lib/README.md`](../lib/README.md), the Nix library
- [`db/README.md`](../db/README.md), the Flathub database
- [`seccomp/README.md`](../seccomp/README.md), the seccomp filters
- [`tests/vm/README.md`](../tests/vm/README.md), the VM tests
- [`tests/probe/README.md`](../tests/probe/README.md), the comparison with a
  real Flatpak
- [`tests/apps/README.md`](../tests/apps/README.md), the app matrix's files
