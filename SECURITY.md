# Security policy

flatnix is a sandbox. A way for a sandboxed app to get more than its
profile grants is a security bug, and so is a way for a package to give
itself more than flatnix's rules allow.

## Reporting a vulnerability

Report it privately through GitHub: on the repository page, open
**Security**, then **Report a vulnerability**. Please do not open a public
issue or pull request for it.

Include what is needed to reproduce it: the flatnix commit, the nixpkgs
revision, the app or a minimal package, the relevant `security.flatnix`
settings, and the output of
`flatnix-run --profile <profile> --print-bwrap-args` if it is about the
sandbox itself. A NixOS VM test that shows the problem is the most useful
form (see [`tests/vm/README.md`](tests/vm/README.md)).

Fixes are developed in the private advisory and released with a note in
[`CHANGELOG.md`](CHANGELOG.md); the advisory is published once the fix is
on `main`.

## Supported versions

Only the latest commit of `main` is supported. There are no maintained
release branches.

## Threat model in short

The full model is in [`docs/architecture.md`](docs/architecture.md) §1 and
in the README's *Threat model and comparison with Flatpak*.

- **Untrusted:** the sandboxed app, and everything its package ships
  (desktop files, metainfo, D-Bus services, systemd units, the app ID it
  claims).
- **Trusted:** the launcher, bwrap, xdg-dbus-proxy, the portals, the
  compositor, your Nix configuration, and every other process running as
  your user.
- **Goal:** an app gets about the confinement it would have as the Flathub
  Flatpak of the same app, never more. Flathub grants that run code on the
  host are not applied unless you grant them yourself.

In scope, for example:

- escaping the bwrap sandbox, or reading or writing host files, sockets or
  D-Bus names that the profile does not grant;
- a package that obtains another app's ID, a Flathub match it should not
  get, or a host-escape grant;
- an unwrapped launch path (desktop file, D-Bus service, systemd unit,
  autostart entry) that flatnix claims to rewrite;
- seccomp, environment or mount differences that make flatnix weaker than
  Flatpak where `docs/architecture.md` §7 says it is identical or stronger;
- the launcher following symlinks that the app planted in a directory it
  can write, such as its `persist=` or cache directories (the
  CVE-2024-42472 class).

Out of scope (documented limitations; see the README's *Known gaps* and
[`docs/security-tradeoffs.md`](docs/security-tradeoffs.md)):

- what an app can do with the permissions it is granted, such as
  `--filesystem=home`, `--filesystem=host` or `--socket=x11`;
- apps that flatnix leaves unsandboxed: built-in excludes, `exclude`,
  `apps.<name>.enable = false`, `defaultPolicy = "unsandboxed"`, and
  launches by raw store path;
- packages classified as system components (they ship a session file, a
  portal backend, a system D-Bus service, a polkit action or a system unit
  that starts their own programs), which stay unsandboxed by design
  (`docs/architecture.md` §5.1); the report flags them;
- Chromium's and Electron's own renderer sandbox where it is switched off
  (`chromiumSandbox = "disabled"`, the Electron default without Spawn) or
  the browser is left unwrapped (`"unsandboxed-app"`, the browser default
  without Spawn); with Spawn the default is zypak, which keeps it;
- attacks that need code already running on the host as your user, such as
  running `flatnix-run` with a crafted profile.
