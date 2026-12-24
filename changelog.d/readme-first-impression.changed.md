- The README is much shorter. It starts with what flatnix does, a demo and
  `nix run` for a VM. The FAQ, the first hour, the comparison with other tools,
  the compatibility page and the documentation index are shorter and plainer
  too. The long pages in `docs/` say the same as before in shorter sentences.
  The commands to try in the demo VM moved to
  [examples/README.md](examples/README.md#the-demo-vm).
- The README's demo is recorded in a VM test (`vm-demo`, `just demo`,
  [docs/media/README.md](docs/media/README.md)).
- The template's comment and the FAQ build the demo VM with `nix build`. That
  works without `nixos-rebuild` on any Linux with Nix.
