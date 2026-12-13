# SPDX-License-Identifier: LGPL-2.1-or-later
#
# Checks with the real Home Manager (the flake's checks-only `home-manager`
# input), merged into `checks.<system>` by tests/default.nix:
#
#   eval-home-manager-nixos       HM's NixOS module with useUserPackages and
#                                 useGlobalPkgs: the flatnix HM module is
#                                 injected through sharedModules, the user's
#                                 home.packages are wrapped one by one, and
#                                 the NixOS hook leaves the aggregate
#                                 `home-manager-path` alone (passthrough).
#   eval-home-manager-standalone  homeManagerConfiguration with the module:
#                                 wrapped packages, no warnings or failed
#                                 assertions, nix-store tool set.
#   home-manager-standalone       the standalone activationPackage builds.
#
# The VM tests that run the wrapped apps are tests/vm/home-manager.nix.
{
  pkgs,
  self,
  nixpkgs,
  home-manager,
}:
let
  inherit (pkgs) lib;
  inherit (pkgs.stdenv.hostPlatform) system;

  evalCheck =
    name: value:
    pkgs.runCommand "flatnix-${name}" { value = builtins.unsafeDiscardStringContext value; } ''
      printf '%s\n' "$value" > $out
    '';

  homePackages = [
    pkgs.gnome-calculator # Flathub-matched (org.gnome.Calculator)
    pkgs.swayimg # unmatched -> strict profile
    pkgs.ripgrep # terminal-only -> passthrough at build time
  ];

  hmUser.home = {
    stateVersion = "26.05";
    # nixpkgs and Home Manager are locked independently (both follow their
    # unstable branches); the check is about release names, not flatnix.
    enableNixpkgsReleaseCheck = false;
    packages = homePackages;
  };

  nixos = nixpkgs.lib.nixosSystem {
    modules = [
      self.nixosModules.default
      home-manager.nixosModules.home-manager
      {
        nixpkgs.hostPlatform = system;
        boot.isContainer = true;
        networking.hostName = "flatnix-hm";
        system.stateVersion = "26.05";
        xdg.portal = {
          enable = true;
          extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
          config.common.default = "gtk";
        };
        users.users.alice.isNormalUser = true;
        security.flatnix.enable = true;
        home-manager = {
          useUserPackages = true;
          useGlobalPkgs = true;
          users.alice = hmUser;
        };
      }
    ];
  };

  standalone = home-manager.lib.homeManagerConfiguration {
    inherit pkgs;
    modules = [
      self.homeManagerModules.default
      hmUser
      {
        home.username = "alice";
        home.homeDirectory = "/home/alice";
        security.flatnix.enable = true;
      }
    ];
  };

  byName = list: n: lib.findFirst (x: lib.getName x == n) null list;
  isWrapped = x: x != null && (x.flatnixWrapped or false);
  failed = cfg: map (a: a.message) (lib.filter (a: !a.assertion) cfg.assertions);

  # Each GUI package in `list` is its own wrapper (not one aggregate).
  checkWrapped =
    name: list:
    assert lib.assertMsg (isWrapped (
      byName list "gnome-calculator"
    )) "${name}: gnome-calculator is not wrapped";
    assert lib.assertMsg (isWrapped (byName list "swayimg")) "${name}: swayimg is not wrapped";
    assert lib.assertMsg (
      (byName list "gnome-calculator").drvPath != (byName list "swayimg").drvPath
    ) "${name}: gnome-calculator and swayimg share a wrapper";
    assert lib.assertMsg (byName list "ripgrep" != null) "${name}: ripgrep missing";
    true;
in
{
  eval-home-manager-nixos =
    let
      cfg = nixos.config;
      hm = cfg.home-manager.users.alice;
      userPkgs = cfg.users.users.alice.packages;
      hmPath = lib.findFirst (p: lib.getName p == "home-manager-path") null userPkgs;
    in
    assert checkWrapped "eval-home-manager-nixos" hm.home.packages;
    # the injected module inherits the NixOS settings
    assert lib.assertMsg hm.security.flatnix.enable "eval-home-manager-nixos: HM module not enabled";
    # useUserPackages: the aggregate lands in users.users.alice.packages and
    # the NixOS hook passes it through untouched (it is home.path itself)
    assert lib.assertMsg (
      hmPath != null
    ) "eval-home-manager-nixos: no home-manager-path in users.users.alice.packages";
    assert lib.assertMsg (
      !(hmPath.flatnixWrapped or false)
    ) "eval-home-manager-nixos: home-manager-path was wrapped by the NixOS hook";
    assert lib.assertMsg (
      hmPath.drvPath == hm.home.path.drvPath
    ) "eval-home-manager-nixos: users.users.alice.packages holds a modified home-manager-path";
    assert lib.assertMsg (
      cfg.warnings == [ ]
    ) "eval-home-manager-nixos: NixOS warnings: ${toString cfg.warnings}";
    assert lib.assertMsg (
      hm.warnings == [ ]
    ) "eval-home-manager-nixos: HM warnings: ${toString hm.warnings}";
    assert lib.assertMsg (
      failed hm == [ ]
    ) "eval-home-manager-nixos: failed HM assertions: ${toString (failed hm)}";
    # the per-user report only lists home.packages
    assert lib.assertMsg (
      hm.home ? flatnixReport
    ) "eval-home-manager-nixos: home.flatnixReport missing";
    evalCheck "eval-home-manager-nixos" cfg.system.build.toplevel.drvPath;

  eval-home-manager-standalone =
    let
      cfg = standalone.config;
    in
    assert checkWrapped "eval-home-manager-standalone" cfg.home.packages;
    assert lib.assertMsg (
      cfg.warnings == [ ]
    ) "eval-home-manager-standalone: warnings: ${toString cfg.warnings}";
    assert lib.assertMsg (
      failed cfg == [ ]
    ) "eval-home-manager-standalone: failed assertions: ${toString (failed cfg)}";
    evalCheck "eval-home-manager-standalone" standalone.activationPackage.drvPath;

  home-manager-standalone = standalone.activationPackage;
}
