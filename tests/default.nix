# SPDX-License-Identifier: LGPL-2.1-or-later
#
# Further flake checks, merged into `checks.<system>` by flake.nix:
#
#   import ./tests { inherit pkgs self; packages = p; flatnix = mkFlatnix pkgs; }
#
# Currently the NixOS VM tests (tests/vm, see tests/vm/README.md). Other test
# suites (launcher-unit, golden-argv, wrap-*, db-schema; architecture.md 4.6)
# are added here by their owners as `// import ./<suite> { ... }`.
{
  pkgs,
  self,
  packages,
  ...
}:

import ./vm { inherit pkgs self packages; }
