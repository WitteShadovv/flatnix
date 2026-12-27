# SPDX-License-Identifier: GPL-3.0-or-later
#
# `flatnix run <installable>` (docs/configuration.md, "Running a package
# imperatively"; docs/security-tradeoffs/05-what-stays-unsandboxed.md 5.7).
#
# The modules write a file (modules/wrap.nix imperativeRunFile) that
# applies this function to the configuration's settings (store paths and
# the global options, as JSON) and to its nixpkgs source, both read by
# their NAR hash (pure evaluation reads a store path no other way).
# `flatnix run` looks up the NAR hashes of the file and its references
# with `nix path-info` and evaluates the flake output as `nix run` does,
# in pure mode:
#
#   nix eval --json --option pure-eval true --no-write-lock-file \
#     --apply 'package: let r = builtins.fromJSON "<request>"; in
#       import (<the file, fetched by its NAR hash>) r package' \
#     -- <installable>
#
# Nix looks up the attribute and locks the flake's inputs in memory, as for
# `nix run`. The request (the file, the NAR hashes, flake reference,
# attribute path and app ID) is JSON data in one escaped string literal,
# never Nix code; the function around it is fixed. Pure evaluation keeps
# the flake's Nix code from reading the environment and files by absolute
# path, and nothing from the user's home directory (nixpkgs overlays or
# config.nix) reaches the builder. It does not keep the user's files from
# the flake: as with `nix run`, a flake can name any file the user can read
# as an input (`path:`, `git+file:`, `tarball+file:`), which Nix copies into
# the world-readable store and the flake's code can read and send out
# (docs/security-tradeoffs/05-what-stays-unsandboxed.md 5.7).
{
  settings,
  nixpkgs,
}:
{
  flakeRef,
  attrPath ? "",
  appId ? "",
  ...
}:
# the flake output `nix eval` found for the installable
package:
let
  # A store path that is only referred to, not read: a string with its
  # context, so that the wrapper refers to it (it is in the closure of the
  # generated file, so it is valid).
  sp =
    p:
    builtins.appendContext p {
      ${p} = {
        path = true;
      };
    };
  # A tool path (`/nix/store/<hash>-<name>/bin/x`) with the context of its
  # store path, so that the wrapper refers to it; paths outside the store
  # (the NixOS module's tools.nixStore, /run/current-system/...) stay as
  # they are.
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
  basePkgs = import nixpkgs {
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
    build-check = sp settings.packages.buildCheck;
    zypak = sp settings.packages.zypak;
  };

  shown = "${flakeRef}${lib.optionalString (attrPath != "") "#${attrPath}"}";
  checked =
    if lib.isDerivation package then package else throw "flatnix run: ${shown} is not a package";

  wrapped = flatnix.wrapImperative {
    package = checked;
    appId = if appId == "" then null else appId;
    settings = settings.wrap // {
      tools = builtins.mapAttrs (_: withContext) (settings.wrap.tools or { });
    };
  };
in
{
  inherit (wrapped) drvPath;
  # what `nix run` starts: meta.mainProgram, else the name without version
  program = checked.meta.mainProgram or (lib.getName checked);
  inherit (checked) name;
}
