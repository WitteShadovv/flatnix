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
- `flatnix-run --version` (`flatnix-run` is the program on the `exec` line of a wrapped app's script):
- nixpkgs revision:
- NixOS or Home Manager (standalone?), architecture:
- Desktop or compositor, and xdg-desktop-portal backends:
- Relevant `security.flatnix` settings:

### Logs

<!-- Run `FLATNIX_DEBUG=1 <app> 2>&1`. For D-Bus problems, also
     `FLATNIX_LOG_DBUS=session <app>` (or system, a11y).
     Remove user names, home paths and anything else personal before posting. -->

```text
```
