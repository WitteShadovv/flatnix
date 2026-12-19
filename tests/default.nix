# SPDX-License-Identifier: GPL-3.0-or-later
#
# Further flake checks, merged into `checks.<system>` by flake.nix:
#
#   import ./tests { inherit pkgs self home-manager; packages = p; flatnix = mkFlatnix pkgs; }
#
# The NixOS VM tests (tests/vm, see tests/vm/README.md) and the Home Manager
# checks (./home-manager.nix), which need the checks-only `home-manager`
# flake input; without it (`home-manager = null`) they are left out. Other
# test suites (launcher-unit, golden-argv, wrap-*, db-schema; architecture.md
# 4.6) are added here by their owners as `// import ./<suite> { ... }`.
# vm-app-matrix is the self-test of the app matrix (docs/app-matrix.md 3.6).
{
  pkgs,
  self,
  packages,
  home-manager ? null,
  ...
}:

import ./vm {
  inherit
    pkgs
    self
    packages
    home-manager
    ;
}
// {
  vm-app-matrix = (import ./apps/vm.nix { inherit pkgs self packages; }).check;
}
// pkgs.lib.optionalAttrs (home-manager != null) (
  import ./home-manager.nix {
    inherit pkgs self home-manager;
    inherit (self.inputs) nixpkgs;
  }
)
