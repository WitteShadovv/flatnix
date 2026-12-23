- The README says up front that flatnix is experimental and written by LLM
  coding agents, says who it is for and who should use something else,
  starts with a demo recorded in a NixOS VM test (`vm-demo`, `just demo`;
  [docs/media/README.md](docs/media/README.md)), has a "Try it in a VM"
  path that works on any Linux with Nix and KVM, and summarises the app
  matrix, the confinement figures and the costs. Its comparison table now
  has plain nixpkgs, D-Bus filtering and network rows, and its limits name
  the incomplete host-escape list, the app-identity trade-off and the
  PulseAudio exposure.
- `docs/comparison.md` describes the opt-in private network namespace
  (`apps.<name>.network`), and the comparison pages give the current
  version.
