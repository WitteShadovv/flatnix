# SPDX-License-Identifier: GPL-3.0-or-later
#
# The `flatpak` shim, shared by the NixOS and Home Manager modules
# (docs/architecture.md 6.15). xdg-desktop-portal's Background and
# DynamicLauncher portals write Exec lines `flatpak run [--command=..]
# <appId> ...` that are run later through PATH; the shim, installed as
# `bin/flatpak` ahead of any real one, starts flatnix apps with flatnix-run
# and hands everything else to the real flatpak unchanged.
#
# The app index (app id -> profile) is built from the installed packages'
# share/flatnix/<appId>.profile.json; the shim reads only the indexes its
# configuration names, and only if they and the profiles they name resolve
# into the store.
{
  lib,
  pkgs,
  cfg, # security.flatnix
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
rec {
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
        ${pkgs.python3}/bin/python3 -I ${./flatpak-shim-index.py} "$NIX_ATTRS_JSON_FILE" "$out"
      '';

  # The shim as `bin/flatpak`, with its configuration in
  # share/flatnix-shim/config.json (that file also marks the package as a
  # shim, so no shim ever takes another for the real flatpak).
  #   realFlatpak  absolute path, or null (search PATH for a non-shim one)
  #   indexes      app indexes, in order
  #   hostFlatpak  "dispatch", or "yield" (a real flatpak found at run time
  #                takes every call; the shim is inert)
  package =
    {
      realFlatpak,
      indexes,
      hostFlatpak ? "dispatch",
    }:
    pkgs.runCommand "flatnix-flatpak-shim"
      {
        nativeBuildInputs = [ pkgs.makeBinaryWrapper ];
        config = builtins.toJSON {
          schemaVersion = 1;
          flatnixRun = "${cfg.package}/bin/flatnix-run";
          inherit
            realFlatpak
            indexes
            storeDir
            hostFlatpak
            ;
        };
        passAsFile = [ "config" ];
        # never wrapped by the package hooks (it has no desktop entry anyway)
        passthru.flatnixSkip = true;
        meta = {
          description = "flatnix's `flatpak` shim: `flatpak run <flatnix app>` starts the sandboxed app";
          mainProgram = "flatpak";
          # ahead of a real flatpak in the same profile (bin/flatpak)
          priority = -10;
        };
      }
      ''
        mkdir -p $out/bin $out/share/flatnix-shim
        cp "$configPath" $out/share/flatnix-shim/config.json
        makeBinaryWrapper ${cfg.package}/bin/flatpak-shim $out/bin/flatpak \
          --add-flags "--flatnix-config=$out/share/flatnix-shim/config.json --"
      '';

  # The warning when the shim is off because of a (host) Flatpak and no
  # choice was made. `why` ends the first sentence.
  offWarning = why: ''
    security.flatnix: the `flatpak` shim for flatnix apps is OFF: ${why}
    Portals write `flatpak run <app id>` command lines for apps; without the
    shim they reach the real Flatpak, which does not have flatnix apps, so
    they fail:
      - Background portal: flatnix apps that ask to be started at login
        (RequestBackground with autostart) are not started;
      - DynamicLauncher portal: launchers that flatnix apps install (web
        apps, shortcuts) do not start;
      - `flatpak run <flatnix app id>` in scripts and desktop entries.
    `flatpak ps`, `flatpak kill` and the portal's background monitor are
    unaffected (the real flatpak sees flatnix instances).
    To turn the shim on, set
      security.flatnix.flatpakShim.enable = true;
    It then comes first in PATH as `flatpak`: `flatpak run` of a flatnix
    app id starts the flatnix app, every other call reaches the real
    flatpak with its arguments unchanged.
    To keep it off and silence this warning, set
      security.flatnix.flatpakShim.enable = false;
    See README.md, "Background apps, autostart and launchers".
  '';

  # Standalone Home Manager, `flatpakShim.enable = null`: the shim is
  # installed in "yield" mode; before writeBoundary, look for a host
  # flatpak the way the shim does at run time (PATH, then the shim's
  # fallback directories; flatnix shims skipped) and warn if there is one.
  # Home Manager's activation PATH is usually not the session's, so the
  # fallback directories are what finds a distribution's flatpak.
  hostFlatpakCheck = warning: ''
    flatnixHostFlatpak=
    IFS=: read -r -a flatnixDirs <<< "''${PATH:-}"
    for d in "''${flatnixDirs[@]}" /run/current-system/sw/bin /usr/local/bin /usr/bin /bin; do
      case "$d" in /*) ;; *) continue ;; esac
      f="$d/flatpak"
      if [ -f "$f" ] && [ -x "$f" ]; then
        r=$(${pkgs.coreutils}/bin/readlink -f "$f") || continue
        if [ -e "$(${pkgs.coreutils}/bin/dirname "$r")/../share/flatnix-shim/config.json" ]; then
          continue
        fi
        flatnixHostFlatpak=$f
        break
      fi
    done
    if [ -n "$flatnixHostFlatpak" ]; then
      flatnixWarning=${lib.escapeShellArg warning}
      warnEcho "''${flatnixWarning//@FOUND@/"$flatnixHostFlatpak"}"
    fi
  '';
}
