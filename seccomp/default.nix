# SPDX-License-Identifier: LGPL-2.1-or-later
#
# Standalone entry point:
#   nix-build seccomp            -> filters (16 .bpf files)
#   nix-build seccomp -A generator
{
  pkgs ? import <nixpkgs> { },
}:
let
  generator = pkgs.callPackage ./package.nix { };
  filters = pkgs.callPackage ./filters.nix { flatnix-seccomp-gen = generator; };
in
filters // { inherit generator filters; }
