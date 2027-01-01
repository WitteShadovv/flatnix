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
  # output path -> { name; pname; path; } (the package an error message
  # names; pname is the `apps.<name>` key, lib.getName; path the store path
  # of the original a wrapper was made from, which tells two builds of one
  # name apart; never an input of the index)
  namesOf =
    ps:
    lib.listToAttrs (
      lib.concatMap (
        p:
        map (o: {
          name = builtins.unsafeDiscardStringContext o;
          value = {
            inherit (p) name;
            pname = lib.getName p;
            path = builtins.unsafeDiscardStringContext (
              toString (if lib.isDerivation (p.unwrapped or null) then p.unwrapped else p)
            );
          };
        }) (outputsOf p)
      ) (lib.filter lib.isDerivation ps)
    );
in
{
  # The app index of `apps` (every user) and `users` (name -> packages).
  # One app ID belongs to one package per section (docs/architecture.md
  # 6.15): two packages whose own profiles claim it fail the build. `label`
  # names the `apps` list in that message.
  index =
    {
      apps,
      users ? { },
      label ? "the installed packages",
    }:
    pkgs.runCommand "flatnix-apps-index.json"
      {
        __structuredAttrs = true;
        allowSubstitutes = false;
        preferLocalBuild = true;
        flatnix = {
          inherit storeDir;
          apps = pathsOf apps;
          appsLabel = label;
          users = lib.filterAttrs (_: v: v != [ ]) (lib.mapAttrs (_: pathsOf) users);
          packages = namesOf (apps ++ lib.concatLists (builtins.attrValues users));
        };
      }
      ''
        ${pkgs.python3}/bin/python3 -I ${./app-index.py} "$NIX_ATTRS_JSON_FILE" "$out"
      '';

  # The list of the apps that a launcher fetches and sandboxes at their first
  # start (modules/findings.nix deferredApps), with the sections of the index,
  # for flatnix-migrate, the `flatnix` command and the `flatpak` shim. A file
  # of its own: readers of the index refuse fields they do not know, also
  # those of an older generation.
  deferred =
    {
      apps,
      users ? { },
    }:
    pkgs.writeText "flatnix-deferred-apps.json" (
      builtins.toJSON {
        schemaVersion = 1;
        inherit apps;
        users = lib.filterAttrs (_: v: v != [ ]) users;
      }
    );

  # flatnix-migrate reading `indexes` and `deferred` (absolute paths, in
  # order), with the nix-instantiate of the configuration.
  migrate =
    {
      indexes,
      deferred,
      nixInstantiate,
    }:
    pkgs.callPackage ../migrate/package.nix { inherit indexes deferred nixInstantiate; };

  # The `flatnix` command (`flatnix list`, `flatnix info`, `flatnix report`;
  # launcher/src/bin/flatnix.rs) of `launcher`, reading `indexes` (as the
  # `flatpak` shim), the lists `deferred` with `nixInstantiate` (as
  # flatnix-migrate) and the reports in `reportDirs` (directories with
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
      deferred,
      nixInstantiate,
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
            inherit
              indexes
              deferred
              nixInstantiate
              reportDirs
              storeDir
              ;
          }
          // lib.optionalAttrs (vulnix != null) { vulnix = lib.getExe vulnix; }
          // lib.optionalAttrs (imperativeRun != null) { inherit imperativeRun; }
        );
        passAsFile = [ "config" ];
        preferLocalBuild = true;
        passthru = {
          inherit
            indexes
            deferred
            reportDirs
            vulnix
            ;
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
