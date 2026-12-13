# SPDX-License-Identifier: GPL-3.0-or-later
#
# Spawn wiring shared by the NixOS and Home Manager modules (docs/spawn.md
# 2.2). flatpak-portal starts `$FLATPAK run …` with the caller instance's
# run-environ as its environment, so the configuration of flatnix-spawn
# cannot travel in the portal unit's environment: it is baked into a
# program in the store. That program is a compiled wrapper
# (makeBinaryWrapper, no shell: run-environ may carry BASH_ENV/ENV) that
# runs `flatnix-spawn --flatnix-config=<json> -- "$@"`.
{
  lib,
  pkgs,
  cfg, # security.flatnix
  realFlatpak, # absolute path or null
}:
let
  configJson = pkgs.writeText "flatnix-spawn-config.json" (
    builtins.toJSON {
      schemaVersion = 1;
      inherit realFlatpak;
      inherit (cfg.spawn) maxInstances;
    }
  );

  program =
    pkgs.runCommand "flatnix-spawn-program"
      {
        nativeBuildInputs = [ pkgs.makeBinaryWrapper ];
        meta.mainProgram = "flatnix-spawn-program";
      }
      ''
        makeBinaryWrapper ${cfg.package}/bin/flatnix-spawn $out/bin/flatnix-spawn-program \
          --add-flags "--flatnix-config=${configJson} --"
      '';

  portalPackage = cfg.spawn.flatpakPortalPackage;
in
{
  inherit configJson program;

  # The value of FLATPAK for flatpak-portal.
  flatpakProgram = "${program}/bin/flatnix-spawn-program";

  # Mode A (no system Flatpak): flatnix runs the portal itself.
  unitName = "flatnix-flatpak-portal";
  execStart = "${portalPackage}/libexec/flatpak-portal";

  dbusService = pkgs.writeTextDir "share/dbus-1/services/org.freedesktop.portal.Flatpak.service" ''
    [D-BUS Service]
    Name=org.freedesktop.portal.Flatpak
    Exec=${portalPackage}/libexec/flatpak-portal
    SystemdService=flatnix-flatpak-portal.service
  '';

  dbusServiceText = ''
    [D-BUS Service]
    Name=org.freedesktop.portal.Flatpak
    Exec=${portalPackage}/libexec/flatpak-portal
    SystemdService=flatnix-flatpak-portal.service
  '';

  # flatpak-portal >= 1.12 (Spawn version 6: usr-fd, SHARE_PIDS) and with
  # the CVE-2021-21261 fix (env-fd, >= 1.10.0).
  portalVersionOk = lib.versionAtLeast (lib.getVersion portalPackage) "1.12";
}
