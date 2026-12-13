---
name: Bug report
about: An app fails or behaves differently under flatnix, or flatnix misbehaves
labels: bug
---

<!-- A sandbox escape or another vulnerability? Do not file it here: see SECURITY.md. -->

**What happened, and what you expected**

**The app**
- package (nixpkgs attribute and version):
- its line in `system.build.flatnixReport` / `home.flatnixReport`:
- does it work with `security.flatnix.apps.<name>.enable = false`?

**Setup**
- flatnix commit:
- nixpkgs revision:
- NixOS or Home Manager (standalone?), architecture:
- desktop / compositor, and xdg-desktop-portal backends:
- relevant `security.flatnix` settings:

**Logs**
<!-- FLATNIX_DEBUG=1 <app> 2>&1, and if it is about D-Bus: FLATNIX_LOG_DBUS=session <app>.
     Remove user names, home paths and anything else personal before posting. -->

```
```
