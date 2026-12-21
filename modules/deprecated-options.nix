# SPDX-License-Identifier: GPL-3.0-or-later
#
# Renamed, deprecated and removed options of the NixOS and Home Manager
# modules, read from ./deprecated-options.json (CONTRIBUTING.md,
# "Deprecating options"):
#
#   imports = import ./deprecated-options.nix { inherit lib; variant = "nixos"; };
#
# - renamed: lib.mkRenamedOptionModule. The old name keeps working and
#   warns; its value goes to the new option.
# - deprecated: the old option is still accepted, has no effect and warns.
#   For an option whose feature is gone, before it is removed.
# - removed: lib.mkRemovedOptionModule. Setting the option fails evaluation
#   with the entry's message. Only for an option that was `renamed` or
#   `deprecated` for its whole deprecation window, and only in a minor
#   release while the version is 0.x or a major release from 1.0 on
#   (docs/releasing.md 1.1 and 5.1); a later minor release may drop the
#   entry.
#
# Every entry has `since` (the release that made the change, "unreleased"
# until it is tagged, then its version without the `v`, such as "0.2.0";
# the deprecation window of CONTRIBUTING.md is counted from it) and
# `testValue`, a value the check
# `eval-deprecated-options` (tests/flake-checks.nix) sets the old option to.
# `modules` (default both) limits an entry to "nixos" or "home-manager".
# Option paths are lists of attribute names. Entries name top-level options
# only: a submodule such as `apps.<name>` has no `warnings` of its own.
{
  lib,
  variant,
  entries ? lib.importJSON ./deprecated-options.json,
}:
let
  inherit (lib) showOption;

  fields = {
    renamed = [
      "from"
      "to"
      "since"
      "testValue"
    ];
    deprecated = [
      "option"
      "since"
      "message"
      "testValue"
    ];
    removed = [
      "option"
      "since"
      "message"
      "testValue"
    ];
  };

  valid =
    kind: e:
    let
      missing = lib.filter (k: !(e ? ${k})) fields.${kind};
      badModules = lib.subtractLists variants (e.modules or [ ]);
    in
    if missing != [ ] then
      throw "modules/deprecated-options.json: a ${kind} entry lacks ${lib.concatStringsSep ", " missing}: ${builtins.toJSON e}"
    else if badModules != [ ] then
      throw "modules/deprecated-options.json: a ${kind} entry names unknown modules ${toString badModules} (${toString variants}): ${builtins.toJSON e}"
    else if
      !(
        builtins.isString e.since
        && (
          e.since == "unreleased"
          || builtins.match "(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)" e.since != null
        )
      )
    then
      throw "modules/deprecated-options.json: a ${kind} entry's since is neither \"unreleased\" nor a version such as \"0.2.0\": ${builtins.toJSON e}"
    else
      e;

  variants = [
    "nixos"
    "home-manager"
  ];

  unknownKinds = lib.subtractLists (lib.attrNames fields) (lib.attrNames entries);

  # the old option of each entry: an option is renamed, deprecated or
  # removed, never two of them (an entry moves between lists, section 2 of
  # docs/releasing.md)
  checked = kind: map (valid kind) (entries.${kind} or [ ]);
  oldNames =
    map (e: showOption e.from) (checked "renamed")
    ++ map (e: showOption e.option) (checked "deprecated" ++ checked "removed");
  duplicates = lib.unique (lib.filter (n: lib.count (m: m == n) oldNames > 1) oldNames);

  forVariant = kind: lib.filter (e: builtins.elem variant (e.modules or variants)) (checked kind);

  deprecatedModule =
    e:
    { options, ... }:
    {
      options = lib.setAttrByPath e.option (
        lib.mkOption {
          type = lib.types.anything;
          visible = false;
          description = "Deprecated, has no effect: ${e.message}";
        }
      );
      config.warnings = lib.optional (lib.getAttrFromPath e.option options).isDefined "The option `${showOption e.option}' is deprecated and has no effect; a later release removes it. ${e.message}";
    };
in
if unknownKinds != [ ] then
  throw "modules/deprecated-options.json: unknown kinds ${toString unknownKinds} (renamed, deprecated, removed)"
else if duplicates != [ ] then
  throw "modules/deprecated-options.json: listed more than once: ${lib.concatStringsSep ", " duplicates} (move an entry to its new list, do not copy it)"
else
  map (e: lib.mkRenamedOptionModule e.from e.to) (forVariant "renamed")
  ++ map deprecatedModule (forVariant "deprecated")
  ++ map (e: lib.mkRemovedOptionModule e.option e.message) (forVariant "removed")
