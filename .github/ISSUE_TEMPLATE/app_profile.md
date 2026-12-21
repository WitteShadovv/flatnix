---
name: Wrong app match or permissions
about: An app gets the wrong Flathub match, the strict profile although Flathub has it, or is wrapped when it should not be
labels: profile
---

<!-- Apps known to work, and known issues: https://github.com/WitteShadovv/flatnix/blob/main/docs/compatibility.md -->

### The app

- Package (nixpkgs attribute and version):
- The Flathub app ID it should match, if any:
- Its line in `system.build.flatnixReport` or `home.flatnixReport`:

### What is wrong

<!-- For example: "matched org.example.Foo but should be org.example.FooBar",
     "missing --socket=pulseaudio", "a terminal tool got wrapped".
     `flatnix info <appId> --show-permissions` prints the effective permissions.
     `jq '.match, .permissions' <profile>` shows how the app was matched; the
     profile path is in the wrapped program: `cat $(command -v <app>)`. -->

### Workaround you use, if any

<!-- For example: security.flatnix.apps.<name>.appId = "..."; or .permissions = [ ... ]; -->
