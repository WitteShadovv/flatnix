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
  # "Declared by" entries link to the file on GitHub (main, the branch users
  # get) under its repository-relative name, never to a store path.
  root = toString ../.;
  repoUrl = "https://github.com/WitteShadovv/flatnix/blob/main";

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
            url = "${repoUrl}/${rel}";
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
            # Every option, wrapPackage and home.flatnixReport included, is
            # declared in common-options.nix; nixos.nix and home-manager.nix
            # only mount it under security.flatnix.
            _file = ./common-options.nix;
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
    for f in $out/*-options.md; do
      # "Declared by" names the file that declares the options, as a link
      if ! grep -qF '](${repoUrl}/modules/common-options.nix)' "$f"; then
        echo "$f: no link to modules/common-options.nix" >&2; exit 1
      fi
      if grep -nE 'modules/(nixos|home-manager)\.nix|/nix/store/|evaluates to a\(n\)' "$f"; then
        echo "$f: wrong declaration or an unrendered type above" >&2; exit 1
      fi
    done
  ''
