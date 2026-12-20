# SPDX-License-Identifier: GPL-3.0-or-later
#
# `flatnix run <installable>` (docs/configuration.md, "Running a package
# imperatively"; docs/security-tradeoffs/05-what-stays-unsandboxed.md 5.7).
#
# The modules write a file (modules/wrap.nix imperativeRunFile) that applies
# this function to the configuration's settings (store paths and the global
# options, as JSON). `flatnix run` first locks the flake reference with
# `nix flake prefetch --json` and then evaluates that file in pure mode:
#
#   nix eval --json --file <file> flatnixRun --argstr flakeRef <ref> \
#     --argstr locked <prefetch JSON> --argstr attrPath <path> \
#     --argstr appId <id>
#
# (every value an --argstr, never spliced into Nix code; no --impure) and
# builds the derivation it returns. Evaluating the flake runs its Nix code
# as `nix run` does, in the same pure mode: it cannot read files outside
# the store or the environment, and nothing from the user's home
# directory (nixpkgs overlays or config.nix) reaches the builder.
settings:
{
  flakeRef,
  locked,
  attrPath ? "",
  appId ? "",
}:
let
  # A store path of the settings as a string with its context: the settings
  # file is read without context (fromJSON refuses it), and pure evaluation
  # allows neither builtins.storePath nor plain absolute paths. Every path
  # is in the closure of the generated file, so it is in the store.
  sp =
    p:
    builtins.appendContext p {
      ${p} = {
        path = true;
      };
    };
  # A tool path (`/nix/store/<hash>-<name>/bin/x`) with the context of its
  # store path, so that the wrapper refers to it; paths outside the store
  # (tools.nixStore defaults to /run/current-system/...) stay as they are.
  storeRoot =
    s:
    let
      m = builtins.match "(${builtins.storeDir}/[^/]+).*" s;
    in
    if m == null then null else builtins.head m;
  withContext =
    s:
    let
      r = storeRoot s;
    in
    if r == null then
      s
    else
      builtins.appendContext s {
        ${r} = {
          path = true;
        };
      };
  inherit (settings) system;
  # Only to build the wrapper (runCommand, the builder's helpers): no user
  # configuration or overlays, which pure mode would not read anyway.
  basePkgs = import (sp settings.nixpkgs) {
    localSystem = { inherit system; };
    config = { };
    overlays = [ ];
  };
  # The tools the sandbox is made of are the configuration's own (the same
  # store paths as its installed wrappers use), not rebuilt here.
  host = builtins.mapAttrs (_: sp) (builtins.removeAttrs settings.hostTools [ "runtimeShell" ]);
  pkgs = basePkgs // {
    inherit (host)
      bash
      coreutils
      bubblewrap
      ;
    flatpak-xdg-utils = host.xdgUtils;
    xdg-dbus-proxy = host.xdgDbusProxy;
    runtimeShell = withContext settings.hostTools.runtimeShell;
  };
  inherit (pkgs) lib;
  flatnix = import ./default.nix {
    inherit pkgs;
    flatnix-run = sp settings.packages.launcher;
    seccomp-filters = sp settings.packages.seccompFilters;
    database = sp settings.packages.database;
    mkprofile = sp settings.packages.mkprofile;
    zypak = sp settings.packages.zypak;
  };

  # The reference `nix flake prefetch` locked: the same source, by its
  # hash, so pure evaluation accepts it (a dirty Git tree included).
  prefetched = builtins.fromJSON locked;
  lockedRef = builtins.flakeRefToString (
    builtins.removeAttrs prefetched.locked [
      "__final"
      "dirtyRev"
      "dirtyShortRev"
    ]
    // {
      narHash = prefetched.hash;
    }
  );
  flake = builtins.getFlake lockedRef;
  # The attribute paths `nix run` tries for a package (no `apps` outputs:
  # an app is a program path, not a package flatnix can wrap). Attribute
  # names are split at dots; quoted names with dots are not supported.
  path = lib.splitString "." attrPath;
  candidates =
    if attrPath == "" then
      [
        [
          "packages"
          system
          "default"
        ]
        [
          "defaultPackage"
          system
        ]
      ]
    else
      [
        (
          [
            "packages"
            system
          ]
          ++ path
        )
        (
          [
            "legacyPackages"
            system
          ]
          ++ path
        )
      ];
  found = lib.findFirst (p: lib.hasAttrByPath p flake) null candidates;
  shown = lib.concatMapStringsSep ", " (lib.concatStringsSep ".") candidates;
  package =
    if found == null then
      throw "flatnix run: ${flakeRef} provides none of ${shown}"
    else
      let
        p = lib.getAttrFromPath found flake;
      in
      if lib.isDerivation p then
        p
      else
        throw "flatnix run: ${flakeRef}#${lib.concatStringsSep "." found} is not a package";

  wrapped = flatnix.wrapImperative {
    inherit package;
    appId = if appId == "" then null else appId;
    settings = settings.wrap // {
      tools = builtins.mapAttrs (_: withContext) (settings.wrap.tools or { });
    };
  };
in
{
  # `nix eval --file` calls the function only for an attribute path
  flatnixRun = {
    inherit (wrapped) drvPath;
    # what `nix run` starts: meta.mainProgram, else the name without version
    program = package.meta.mainProgram or (lib.getName package);
    attribute = lib.concatStringsSep "." found;
  };
}
