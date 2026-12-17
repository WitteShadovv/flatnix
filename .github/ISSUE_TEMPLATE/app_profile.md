---
name: Wrong app match or permissions
about: An app gets the wrong Flathub match, the strict profile although Flathub has it, or is wrapped when it should not be
labels: profile
---

<!-- Apps known to work, and known issues: https://github.com/WitteShadovv/flatnix/blob/main/docs/compatibility.md -->

**The app**
- package (nixpkgs attribute and version):
- the Flathub app ID it should match, if any:
- its line in `system.build.flatnixReport` / `home.flatnixReport`:

**What is wrong**
<!-- e.g. "matched org.example.Foo but should be org.example.FooBar", "missing --socket=pulseaudio",
     "a terminal tool got wrapped". The output of `jq '.match, .permissions' <profile>` helps
     (the profile path is in the wrapped binary: `cat $(command -v <app>)`). -->

**Workaround you use, if any**
<!-- e.g. security.flatnix.apps.<name>.appId = "..."; or .permissions = [ ... ]; -->
