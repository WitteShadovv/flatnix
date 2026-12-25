# Security policy

flatnix is a sandbox. A way for a sandboxed app to get more than its
profile grants is a security bug. So is a way for a package to give itself
more than flatnix's rules allow.

## Reporting a vulnerability

Report it privately through GitHub: on the repository page, open
**Security**, then **Report a vulnerability**. Please do not open a public
issue or pull request for it.

Include what we need to reproduce it:

- the flatnix commit and the nixpkgs revision
- the app, or a minimal package
- the relevant `security.flatnix` settings
- if it is about the sandbox itself, the output of
  `flatnix-run --profile <profile> --print-bwrap-args`.

A NixOS VM test that shows the problem is the most useful form (see
[`tests/vm/README.md`](tests/vm/README.md)).

We develop the fix in the private advisory and release it with a note in
[`CHANGELOG.md`](CHANGELOG.md). The advisory is published with that release.
`main` gets the fix right after.

## Supported versions

Security fixes go to the latest commit of `main` and to the newest release
line, currently 0.3 (`release-0.3.x`). Older lines get no fixes: update to
the newest version. When a new minor version is released, support moves to
its line.

## Threat model

The full model is in [`docs/architecture.md`](docs/architecture.md) §1 and
in [flatnix and Flatpak](docs/flatpak-comparison.md#threat-model).

- **Untrusted:** the sandboxed app, and everything its package ships:
  desktop files, metainfo, D-Bus services, systemd units, the app ID it
  claims.
- **Trusted:** the launcher, `bwrap`, xdg-dbus-proxy, the portals, the
  compositor, your Nix configuration, and every other process running as
  your user.
- **Goal:** an app gets about the confinement it would have as the Flathub
  Flatpak of the same app. By default it also gets read-only access to your
  [host themes](docs/security-tradeoffs/06-host-exposure.md#61-host-theming)
  and to the [fonts of your Nix
  profiles](docs/security-tradeoffs/06-host-exposure.md#610-host-fonts-system-fonts-and-your-nix-profiles-fonts).
  A fixed list of Flathub grants that run code on the host is not applied
  unless you grant them yourself. Broad grants such as `home` and `host` can
  run code on the host too. flatnix applies them as Flatpak does.

## In scope

Examples of security bugs:

- escaping the `bwrap` sandbox, or reading or writing host files, sockets or
  D-Bus names that the profile does not grant
- a package that obtains another app's ID, a Flathub match it should not
  get, or a host-escape grant
- an unwrapped launch path (desktop file, D-Bus service, systemd unit,
  autostart entry) that flatnix claims to rewrite
- seccomp, environment or mount differences that make flatnix weaker than
  Flatpak where `docs/architecture.md` §7 says it is identical or
  stronger
- the launcher following symlinks that the app planted in a directory it
  can write, such as its `persist=` or cache directories (the
  CVE-2024-42472 class).

## Out of scope

These are documented limitations. [What stays unsandboxed](docs/flatpak-comparison.md#what-stays-unsandboxed)
in the Flatpak comparison and [`docs/security-tradeoffs.md`](docs/security-tradeoffs.md)
describe them.

- What an app can do with the permissions it is granted, such as
  `--filesystem=home`, `--filesystem=host` or `--socket=x11`.
- Apps that flatnix leaves unsandboxed: built-in excludes, `exclude`,
  `apps.<name>.enable = false`, `defaultPolicy = "unsandboxed"`, and
  launches by raw store path.
- Packages classified as system components, which stay unsandboxed by
  design (`docs/architecture.md` §5.1). They ship a session file, a portal
  backend, a system D-Bus service, a polkit action or a system unit that
  starts their own programs. The report lists them and marks those with
  desktop entries.
- Chromium's and Electron's own renderer sandbox where it is switched off
  (`chromiumSandbox = "disabled"`, the Electron default without Spawn). The
  same goes for a browser that is left unwrapped (`"unsandboxed-app"`, the
  browser default without Spawn). With Spawn the default is zypak, which keeps
  Chromium's sandbox.
- Attacks that need code already running on the host as your user, such
  as running `flatnix-run` with a crafted profile.
