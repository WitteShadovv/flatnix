# SPDX-License-Identifier: GPL-3.0-or-later
#
# Rendered option documentation for both modules.
#
#   pkgs.callPackage ./modules/options-doc.nix { }
#     -> $out/nixos-options.md, $out/home-manager-options.md,
#        $out/nixos-options.json, $out/home-manager-options.json
#
# Only the option declarations are evaluated (no NixOS system, no launcher
# build): every default that would need a package has a `defaultText`.
{
  lib,
  pkgs,
  nixosOptionsDoc,
  runCommand,
}:
let
  # "Declared by" entries become repository-relative paths (no store paths,
  # no assumed hosting URL).
  root = toString ../.;

  transformOptions =
    opt:
    opt
    // {
      declarations = map (
        d:
        let
          s = toString d;
          rel = lib.removePrefix "${root}/" s;
        in
        if lib.hasPrefix root s then
          {
            url = rel;
            name = rel;
          }
        else
          d
      ) opt.declarations;
    };

  docFor =
    variant:
    let
      common = import ./common-options.nix {
        inherit lib pkgs variant;
      };
      eval = lib.evalModules {
        modules = [
          {
            _file = if variant == "nixos" then ./nixos.nix else ./home-manager.nix;
            options = {
              security.flatnix = common.options // {
                wrapPackage = common.wrapPackageOption lib.id;
              };
            }
            // lib.optionalAttrs (variant != "nixos") {
              home.flatnixReport = common.hmReportOption pkgs.emptyDirectory;
            };
          }
          { _module.check = false; }
        ];
      };
    in
    nixosOptionsDoc {
      options = {
        inherit (eval.options) security;
      }
      // lib.optionalAttrs (variant != "nixos") { inherit (eval.options) home; };
      inherit transformOptions;
      warningsAreErrors = true;
    };

  nixos = docFor "nixos";
  hm = docFor "home-manager";
in
runCommand "flatnix-options-doc"
  {
    meta = {
      description = "Rendered option documentation of the flatnix NixOS and Home Manager modules";
      homepage = "https://github.com/WitteShadovv/flatnix";
      license = lib.licenses.gpl3Plus;
      platforms = lib.platforms.linux;
    };
  }
  ''
    mkdir -p $out
    cp ${nixos.optionsCommonMark} $out/nixos-options.md
    cp ${hm.optionsCommonMark} $out/home-manager-options.md
    cp ${nixos.optionsJSON}/share/doc/nixos/options.json $out/nixos-options.json
    cp ${hm.optionsJSON}/share/doc/nixos/options.json $out/home-manager-options.json
  ''
