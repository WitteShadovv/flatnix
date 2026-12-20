# SPDX-License-Identifier: GPL-3.0-or-later
#
# `flatnix run <installable>` (docs/configuration.md, "Running a package
# imperatively"; docs/security-tradeoffs/05-what-stays-unsandboxed.md 5.7).
#
# The modules write a file (modules/wrap.nix imperativeRunFile) that applies
# this function to the configuration's settings (store paths and the global
# options, as JSON). `flatnix run` evaluates that file with
#
#   nix eval --impure --json --file <file> flatnixRun --argstr flakeRef <ref> \
#     --argstr attrPath <path> --argstr appId <id>
#
# (every value an --argstr, never spliced into Nix code) and builds the
# derivation it returns. Evaluating the flake runs its Nix code, as
# `nix run` does; flatnix does not sandbox evaluation.
settings:
{
  flakeRef,
  attrPath ? "",
  appId ? "",
}:
let
  sp = builtins.storePath;
  inherit (settings) system;
  pkgs = import (sp settings.nixpkgs) { localSystem = { inherit system; }; };
  inherit (pkgs) lib;
  flatnix = import ./default.nix {
    inherit pkgs;
    flatnix-run = sp settings.packages.launcher;
    seccomp-filters = sp settings.packages.seccompFilters;
    database = sp settings.packages.database;
    mkprofile = sp settings.packages.mkprofile;
    zypak = sp settings.packages.zypak;
  };

  flake = builtins.getFlake flakeRef;
  # The attribute paths `nix run` tries for a package (no `apps` outputs:
  # an app is a program path, not a package flatnix can wrap). Attribute
  # names are split at dots; quoted names with dots are not supported.
  path = lib.splitString "." attrPath;
  candidates =
    if attrPath == "" then
      [
        [
          "packages"
          system
          "default"
        ]
        [
          "defaultPackage"
          system
        ]
      ]
    else
      [
        (
          [
            "packages"
            system
          ]
          ++ path
        )
        (
          [
            "legacyPackages"
            system
          ]
          ++ path
        )
      ];
  found = lib.findFirst (p: lib.hasAttrByPath p flake) null candidates;
  shown = lib.concatMapStringsSep ", " (lib.concatStringsSep ".") candidates;
  package =
    if found == null then
      throw "flatnix run: ${flakeRef} provides none of ${shown}"
    else
      let
        p = lib.getAttrFromPath found flake;
      in
      if lib.isDerivation p then
        p
      else
        throw "flatnix run: ${flakeRef}#${lib.concatStringsSep "." found} is not a package";

  wrapped = flatnix.wrapImperative {
    inherit package;
    appId = if appId == "" then null else appId;
    settings = settings.wrap;
  };
in
{
  # `nix eval --file` calls the function only for an attribute path
  flatnixRun = {
    inherit (wrapped) drvPath;
    # what `nix run` starts: meta.mainProgram, else the name without version
    program = package.meta.mainProgram or (lib.getName package);
    attribute = lib.concatStringsSep "." found;
  };
}
