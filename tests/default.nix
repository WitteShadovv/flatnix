# SPDX-License-Identifier: LGPL-2.1-or-later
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
// pkgs.lib.optionalAttrs (home-manager != null) (
  import ./home-manager.nix {
    inherit pkgs self home-manager;
    inherit (self.inputs) nixpkgs;
  }
)
