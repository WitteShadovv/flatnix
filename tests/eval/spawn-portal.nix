# SPDX-License-Identifier: GPL-3.0-or-later
#
# eval-spawn-portal-edges: the flatpak-portal version check (see
# eval-spawn-portal-version) also guards the portal package of the other
# configurations: the system Flatpak's package when intercepting, and
# Home Manager's spawn.flatpakPortalPackage (not when Spawn is off).
# spawn.realFlatpak must be absolute (the launcher refuses anything else
# at run time; the option type refuses it at evaluation). Imported by
# tests/flake-checks.nix.
{
  pkgs,
  mkSystem,
  hmStub,
  evalCheck,
}:
let
  inherit (pkgs) lib;

  wiring = import ../../modules/spawn.nix {
    inherit lib pkgs;
    cfg = { };
    realFlatpak = null;
  };
  old = pkgs.flatpak // {
    version = "1.16.6";
  };
  oldMessage = wiring.portalVersionMessage "1.16.6";
  failedMessages = cfg: map (a: a.message) (lib.filter (a: !a.assertion) cfg.assertions);
  refusesOld = cfg: builtins.elem oldMessage (failedMessages cfg);

  intercepting =
    package:
    mkSystem {
      services.flatpak = {
        enable = true;
        inherit package;
      };
      security.flatnix = {
        enable = true;
        spawn.interceptFlatpakPortal = true;
      };
    };
  hmPortal =
    extra:
    hmStub.extendModules {
      modules = [
        {
          security.flatnix.spawn = {
            flatpakPortalPackage = old;
          }
          // extra;
        }
      ];
    };

  realFlatpakOk =
    cfg: (builtins.tryEval (builtins.deepSeq cfg.security.flatnix.spawn.realFlatpak true)).success;
  nixosRealFlatpak =
    v:
    (mkSystem {
      services.flatpak.enable = true;
      security.flatnix = {
        enable = true;
        spawn = {
          interceptFlatpakPortal = true;
          realFlatpak = v;
        };
      };
    }).config;
  hmRealFlatpak =
    v:
    (hmStub.extendModules {
      modules = [
        {
          security.flatnix.spawn = {
            interceptFlatpakPortal = true;
            realFlatpak = v;
          };
        }
      ];
    }).config;
in
{
  eval-spawn-portal-edges =
    assert lib.assertMsg (refusesOld (intercepting old).config)
      "eval-spawn-portal-edges: intercepting a system flatpak 1.16.6 passes: ${toString (failedMessages (intercepting old).config)}";
    assert lib.assertMsg (failedMessages (intercepting pkgs.flatpak).config == [ ])
      "eval-spawn-portal-edges: intercepting the pinned flatpak fails: ${toString (failedMessages (intercepting pkgs.flatpak).config)}";
    assert lib.assertMsg (refusesOld
      (hmPortal { }).config
    ) "eval-spawn-portal-edges: Home Manager with flatpak-portal 1.16.6 passes";
    assert lib.assertMsg (
      failedMessages (hmPortal { enable = false; }).config == [ ]
    ) "eval-spawn-portal-edges: Home Manager with Spawn off checks the portal version";
    assert lib.assertMsg (
      !(realFlatpakOk (nixosRealFlatpak "flatpak"))
    ) "eval-spawn-portal-edges: NixOS accepts spawn.realFlatpak = \"flatpak\"";
    assert lib.assertMsg (
      !(realFlatpakOk (hmRealFlatpak "flatpak"))
    ) "eval-spawn-portal-edges: Home Manager accepts spawn.realFlatpak = \"flatpak\"";
    assert lib.assertMsg (realFlatpakOk (
      nixosRealFlatpak "/opt/flatpak/bin/flatpak"
    )) "eval-spawn-portal-edges: NixOS refuses an absolute spawn.realFlatpak";
    assert lib.assertMsg (realFlatpakOk (
      hmRealFlatpak "/opt/flatpak/bin/flatpak"
    )) "eval-spawn-portal-edges: Home Manager refuses an absolute spawn.realFlatpak";
    evalCheck "eval-spawn-portal-edges" (lib.getVersion pkgs.flatpak);
}
