---
name: Bug report
about: An app fails or behaves differently under flatnix, or flatnix misbehaves
labels: bug
---

<!-- A sandbox escape or another vulnerability? Do not report it here: see SECURITY.md. -->

### What happened, and what you expected

### The app

- Package (nixpkgs attribute and version):
- Its line in `system.build.flatnixReport` or `home.flatnixReport`:
- Does it work with `security.flatnix.apps.<name>.enable = false`?

### Setup

- flatnix commit (`nix flake metadata --json | jq -r .locks.nodes.flatnix.locked.rev` in your configuration's flake):
- `flatnix --version`:
- nixpkgs revision:
- NixOS or Home Manager (standalone?), architecture:
- Desktop or compositor, and xdg-desktop-portal backends:
- Relevant `security.flatnix` settings:

### `flatnix doctor`

<!-- Run `flatnix doctor` in your desktop session, as the user whose app fails. -->

```text
```

### Logs

<!-- If the app failed within its first seconds, attach the launcher's log of
     that start: $XDG_RUNTIME_DIR/.flatnix/last-failure/<appId>.log
     (it holds paths and the command line: read it first).
     Otherwise, or as well, run `FLATNIX_DEBUG=1 <app> 2>&1`, and add
     `journalctl -b -t flatnix-run` if it has lines for the app.
     For D-Bus problems, also `FLATNIX_LOG_DBUS=session <app>` (or system, a11y).
     Remove user names, home paths and anything else personal before posting. -->

```text
```
