# SPDX-License-Identifier: GPL-3.0-or-later
#
# The flatnix app index (app id -> profile), shared by the NixOS and Home
# Manager modules, and flatnix-migrate built with the indexes it reads
# (docs/configuration.md, "Moving existing app data"). Built from the installed
# packages' share/flatnix/<appId>.profile.json; readers use an index and the
# profiles it names only if they resolve into the store, so a file planted
# in the home directory is never one.
{
  lib,
  pkgs,
}:
let
  inherit (builtins) storeDir;

  # The outputs buildEnv would link (outputsToInstall), as store paths.
  outputsOf =
    p:
    let
      names = p.meta.outputsToInstall or [ (p.outputName or "out") ];
      outs = map (o: p.${o}) (lib.filter (o: p ? ${o}) names);
    in
    map toString (if outs == [ ] then [ p ] else outs);
  pathsOf = ps: lib.unique (lib.concatMap outputsOf (lib.filter lib.isDerivation ps));
in
{
  # The app index of `apps` (every user) and `users` (name -> packages).
  index =
    {
      apps,
      users ? { },
    }:
    pkgs.runCommand "flatnix-apps-index.json"
      {
        __structuredAttrs = true;
        allowSubstitutes = false;
        preferLocalBuild = true;
        flatnix = {
          inherit storeDir;
          apps = pathsOf apps;
          users = lib.filterAttrs (_: v: v != [ ]) (lib.mapAttrs (_: pathsOf) users);
        };
      }
      ''
        ${pkgs.python3}/bin/python3 -I ${./app-index.py} "$NIX_ATTRS_JSON_FILE" "$out"
      '';

  # flatnix-migrate reading `indexes` (absolute paths, in order).
  migrate = indexes: pkgs.callPackage ../migrate/package.nix { inherit indexes; };
}
