# SPDX-License-Identifier: GPL-3.0-or-later
#
# Per-app override precedence (docs/architecture.md 5.9): with an entry
# keyed by the resolved app ID and one keyed by the package name, the
# package name's value wins, for every scalar option and whichever values
# the two hold. Builds the wrapper of gnome-calculator (org.gnome.Calculator)
# of two consumer systems with the values swapped and reads options.x11 and
# options.spawn from its profile.
#
#   import ./eval/precedence.nix { inherit pkgs mkSystem; }
{ pkgs, mkSystem }:
let
  wrapper =
    byId: byPname:
    (mkSystem {
      security.flatnix = {
        enable = true;
        apps."org.gnome.Calculator" = byId;
        apps.gnome-calculator = byPname;
      };
    }).config.security.flatnix.wrapPackage
      pkgs.gnome-calculator;
  profile = w: "${w}/share/flatnix/org.gnome.Calculator.profile.json";
  a =
    wrapper
      {
        x11 = "flatpak";
        spawn = "all";
      }
      {
        x11 = "deny";
        spawn = "none";
      };
  b =
    wrapper
      {
        x11 = "deny";
        spawn = "none";
      }
      {
        x11 = "flatpak";
        spawn = "all";
      };
in
pkgs.runCommand "flatnix-override-precedence" { nativeBuildInputs = [ pkgs.jq ]; } ''
  jq -c '.options | {x11, spawn}' ${profile a} ${profile b}
  jq -e '.options.x11 == "deny" and .options.spawn == "none"' ${profile a}
  jq -e '.options.x11 == "flatpak" and .options.spawn == "all"' ${profile b}
  touch $out
''
