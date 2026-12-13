# SPDX-License-Identifier: LGPL-2.1-or-later
#
# Option-only stand-in for modules/nixos.nix. It accepts every
# `security.flatnix.*` setting the VM tests use and does nothing, so the
# tests evaluate, and their session preconditions can be exercised
# (`preconditionsOnly = true`), before the real module exists. Never use it
# for anything else: with it nothing is sandboxed.
{ lib, ... }:
{
  options.security.flatnix = lib.mkOption {
    type = lib.types.attrsOf lib.types.anything;
    default = { };
    description = "flatnix VM-test stub (no effect)";
  };
}
