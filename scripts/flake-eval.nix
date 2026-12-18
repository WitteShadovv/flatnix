# SPDX-License-Identifier: GPL-3.0-or-later
#
# What scripts/flake-eval evaluates in one `nix eval` process: a part of
# the flake's outputs for one system, as `nix flake check --no-build`
# would (derivations to their .drvPath, programs of apps, modules and
# overlays to their kind).
#
#   import ./scripts/flake-eval.nix { inherit flake system; part = "outputs"; }
#   import ./scripts/flake-eval.nix { inherit flake system; part = "names"; }
#   import ./scripts/flake-eval.nix { inherit flake system; part = "checks"; checks = [ "lib-tests" ... ]; }
#
# "names" are the checks split by kind: { vm = [ ... ]; other = [ ... ]; }.
# VM tests are the checks named vm-*, and the aliases of one
# (tests/vm/ci-groups.json), as scripts/ci-build counts them.
{
  flake,
  system,
  part,
  checks ? [ ],
}:
let
  inherit (builtins)
    attrNames
    elem
    filter
    fromJSON
    isAttrs
    isFunction
    isPath
    mapAttrs
    readFile
    substring
    ;
  drv = d: d.drvPath;
  # a NixOS or Home Manager module: a path, a function or an attribute set
  module =
    m:
    assert isPath m || isFunction m || isAttrs m || throw "not a module";
    true;
  overlay =
    o:
    assert isFunction o && isFunction (o { }) || throw "not an overlay (final: prev: ...)";
    true;
  groups = fromJSON (readFile ../tests/vm/ci-groups.json);
  isVm = n: substring 0 3 n == "vm-" || elem n (attrNames groups.aliases);
  names = attrNames flake.checks.${system};
in
if part == "outputs" then
  {
    packages = mapAttrs (_: drv) flake.packages.${system};
    devShells = mapAttrs (_: drv) flake.devShells.${system};
    formatter = drv flake.formatter.${system};
    apps = mapAttrs (_: a: a.program) flake.apps.${system};
    nixosModules = mapAttrs (_: module) flake.nixosModules;
    homeManagerModules = mapAttrs (_: module) flake.homeManagerModules;
    overlays = mapAttrs (_: overlay) flake.overlays;
    # the library for this system builds its packages from the same pkgs
    lib = attrNames flake.lib.${system};
  }
else if part == "names" then
  {
    vm = filter isVm names;
    other = filter (n: !isVm n) names;
  }
else if part == "checks" then
  map (n: drv flake.checks.${system}.${n}) checks
else
  throw "flake-eval.nix: unknown part ${part}"
