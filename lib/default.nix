# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix Nix library (docs/interfaces.md section 4).
#
#   flatnix = import ./lib { inherit pkgs; };
#   flatnix.wrapPackage { package = pkgs.gnome-text-editor; }
#   flatnix.mkWrapFn { overrides = { ... }; }          # for `apply = map (...)`
#
# `mkprofile` is the wrapper builder. It defaults to the stdlib-only Python
# implementation in ./mkprofile; a different implementation with the same CLI
# (interfaces.md section 3) can be passed in.
{
  pkgs,
  lib ? pkgs.lib,
  flatnix-run ? pkgs.callPackage ../launcher/package.nix { },
  seccomp-filters ? pkgs.callPackage ../seccomp/filters.nix { },
  database ? pkgs.callPackage ../db { },
  mkprofile ? pkgs.buildPackages.callPackage ./mkprofile/package.nix { },
  build-check ? pkgs.buildPackages.callPackage ./buildcheck/package.nix { },
  zypak ? pkgs.callPackage ../zypak/package.nix { },
}:
let
  impl = import ./wrapPackage.nix {
    inherit
      lib
      pkgs
      mkprofile
      build-check
      flatnix-run
      seccomp-filters
      database
      zypak
      ;
  };
  cli = import ./wrapCli.nix {
    inherit
      lib
      pkgs
      mkprofile
      flatnix-run
      seccomp-filters
      ;
    shared = impl.cliShared;
  };
in
{
  # Flatpak's name of the architecture, which keys `archOverrides`.
  inherit (impl.cliShared) flatpakArch;
  # Sandboxes for command-line tools (docs/cli-sandbox.md).
  inherit (cli) wrapCli mkCliShell cliReport;
  inherit (impl)
    wrapPackage
    wrapPackages
    wrapImperative
    mkWrapFn
    mkProfile
    resolveAppId
    parseFinishArgs
    report
    reportWithSections
    builtinExcludes
    evalSkipReason
    defaultChromiumSandbox
    genuineWrapper
    isClaimedWrapper
    isSelfOptOut
    ;
  inherit mkprofile build-check zypak;

  # The strict default context (architecture.md 5.3), for documentation and
  # the module; the builder computes the same context itself.
  strictContext = {
    shared = [ "ipc" ];
    # Flatpak's canonical (strcmp) order, as the builder writes it
    sockets = [
      "fallback-x11"
      "wayland"
    ];
    devices = [ "dri" ];
    features = [ ];
    filesystems = [ ];
    persistent = [ ];
  };
}
