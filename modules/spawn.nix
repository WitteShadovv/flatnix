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

  portalVersionSafe =
    v: (lib.versionAtLeast v "1.18.6" && lib.versionOlder v "1.19") || lib.versionAtLeast v "1.19.4";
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

  # Whether a flatpak-portal version may front flatnix-spawn: Spawn version
  # 6 (usr-fd, SHARE_PIDS; >= 1.12), the CVE-2021-21261 fix (env-fd) and
  # the CVE-2026-133845 fix (each fd handle of a Spawn call used once;
  # 1.18.6 (1.18.5 was not released), 1.19.4 and later). flatnix-spawn
  # passes every fd the portal gives it to the payload, so it relies on the
  # portal for that (docs/spawn.md 9.4).
  inherit portalVersionSafe;

  portalVersionOk = portalVersionSafe (lib.getVersion portalPackage);

  portalVersionMessage = v: ''
    security.flatnix.spawn: flatpak-portal ${v} is too old for Spawn. It needs
    flatpak >= 1.18.6 (1.19.x: >= 1.19.4), which fixes CVE-2026-133845: older
    portals let a sandboxed caller pass the portal's own fds (its session bus
    connection) to the spawned process, a sandbox escape.
  '';
}
