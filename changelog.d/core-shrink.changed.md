- Launcher: the security-critical core is about 250 lines of code
  smaller (about 38,100 before, about 37,900 after). Usage and help
  text, the rendering of `--print-bwrap-args`, the wording of some
  warnings and the shim's `flatpak ps` moved out of core files, and
  three functions that only tests called left them. No sandbox changes:
  the new `just compare-bwrap-args` runs `flatnix-run` from the base
  branch and from the working tree over a set of profiles and requires
  the same dry-run arguments, permission output, refusals and messages
  ([docs/security-core.md §6](docs/security-core.md#6-shrinking-the-core)).
