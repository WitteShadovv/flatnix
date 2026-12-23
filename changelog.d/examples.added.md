- `examples/`: commented configurations to copy from, most with the
  `flatnix info --show-permissions` or report output they gave: the NixOS module with a
  few apps, narrowing one app's Flathub grant (and what that breaks), Home
  Manager with `xdg.desktopEntries`, a flake with flatnix as an input, and a
  CLI sandbox. The `examples` check evaluates them
  ([examples/README.md](examples/README.md)).
- A standalone Home Manager template:
  `nix flake init -t github:WitteShadovv/flatnix#home-manager`
  (checked by `template-home-manager`).
