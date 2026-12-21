# SPDX-License-Identifier: GPL-3.0-or-later
#
# The flatnix app index (app id -> profile), shared by the NixOS and Home
# Manager modules, and flatnix-migrate and the `flatnix` command built with
# the indexes they read (docs/configuration.md, "Moving existing app data").
# Built from the installed packages' share/flatnix/<appId>.profile.json;
# readers use an index and the profiles it names only if they resolve into
# the store, so a file planted in the home directory is never one.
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

  # The `flatnix` command (`flatnix list`, `flatnix info`, `flatnix report`;
  # launcher/src/bin/flatnix.rs) of `launcher`, reading `indexes` (as the
  # `flatpak` shim) and the reports in `reportDirs` (directories with
  # report.txt and report.json). All are fixed paths, never store paths
  # of the configuration's packages: the command is one of those packages.
  # `vulnix`: the package `flatnix cves` runs (security.flatnix.cves,
  # docs/cves.md), or null: `flatnix cves` is off.
  # `imperativeRun`: the store path of the file `flatnix run` evaluates
  # (modules/wrap.nix imperativeRunFile), or null: `flatnix run` is off.
  # It depends on the global settings only, never on the packages, so the
  # command may refer to it.
  command =
    {
      launcher,
      indexes,
      reportDirs,
      vulnix ? null,
      imperativeRun ? null,
    }:
    pkgs.runCommand "flatnix-command-${launcher.version}"
      {
        nativeBuildInputs = [ pkgs.makeBinaryWrapper ];
        config = builtins.toJSON (
          {
            schemaVersion = 1;
            inherit indexes reportDirs storeDir;
          }
          // lib.optionalAttrs (vulnix != null) { vulnix = lib.getExe vulnix; }
          // lib.optionalAttrs (imperativeRun != null) { inherit imperativeRun; }
        );
        passAsFile = [ "config" ];
        preferLocalBuild = true;
        passthru = {
          inherit indexes reportDirs vulnix;
          # never wrapped by the flatnix package hooks (no desktop entry anyway)
          flatnixSkip = true;
        };
        meta = {
          description = "Inspect the installed flatnix apps: their permissions, the app list, the report";
          license = lib.licenses.gpl3Plus;
          mainProgram = "flatnix";
          platforms = lib.platforms.linux;
        };
      }
      ''
        mkdir -p $out/bin $out/share/flatnix-command
        cp "$configPath" $out/share/flatnix-command/config.json
        makeBinaryWrapper ${launcher}/bin/flatnix $out/bin/flatnix \
          --add-flags "--flatnix-config=$out/share/flatnix-command/config.json --"
        $out/bin/flatnix --version > /dev/null
      '';
}
