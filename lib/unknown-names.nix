# SPDX-License-Identifier: GPL-3.0-or-later
#
# One message for each name in `given` that is not in `known`. A wrong name
# must not be dropped: without its `netwrok = "no-lan"` an app has more access
# than its configuration says.
{ lib }:
where: known: given:
map (
  name:
  let
    distance = lib.strings.levenshtein name;
    closest = lib.head (lib.sortOn distance known);
    hint =
      if 2 * distance closest <= lib.stringLength name then
        "Did you mean \"${closest}\"?"
      else
        "It has ${lib.concatStringsSep ", " known}.";
  in
  "${where} has no option \"${name}\". ${hint}"
) (lib.attrNames (removeAttrs given known))
