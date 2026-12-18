# SPDX-License-Identifier: GPL-3.0-or-later
#
# A NixOS module that gives a test system the flake's own package set
# instead of a nixpkgs of its own, as NixOS VM tests do for their nodes
# (`node.pkgs`). Used by every nixosSystem of the evaluation checks
# (tests/flake-checks.nix, tests/home-manager.nix, tests/eval/).
#
#   modules = [ (import ./shared-pkgs.nix pkgs) ... ];
#
# With `nixpkgs.hostPlatform` instead, each system instantiates nixpkgs
# again, and every package it uses is evaluated again for that instance:
# about half the evaluation of a small system, repeated for each of the
# checks' many systems (CONTRIBUTING.md, "Evaluation cost"). The package set
# is the same one (same nixpkgs, default configuration, no overlays), so the
# systems and their derivations are unchanged. The `nixpkgs.*` options
# become read-only: a module that sets them fails to evaluate here, which
# the flatnix modules must not do anyway (they take the system's `pkgs`).
pkgs: {
  imports = [ (pkgs.path + "/nixos/modules/misc/nixpkgs/read-only.nix") ];
  nixpkgs.pkgs = pkgs;
}
