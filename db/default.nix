# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix Flathub permission database.
#
#   db = pkgs.callPackage ./db { };
#
#   db                      -> derivation with $out/share/flatnix/*.json
#   db.permissions          -> attrset  appId -> entry   (see README.md for the schema)
#   db.runtimes             -> attrset  "org.gnome.Platform/x86_64/49" -> { context, environment, ... }
#   db.desktopIndex         -> { byDesktopId, byMetainfoId, byBinary, apps, conflicts }
#                              (ambiguous keys are omitted from by*Id, see conflicts)
#   db.meta'                -> generation metadata (source digests, counts)
#   db.lookup "org.gimp.GIMP"              -> entry or null
#   db.appIdForDesktopId "gimp.desktop"    -> "org.gimp.GIMP" or null
#   db.update               -> script that refreshes the JSON in a checkout:
#                              nix run .#flathub-db-update -- db --validate --check-glib
#                              (run from the repo root; see README.md)
#   db.checkAliases         -> lib/data/aliases.json against Flathub and nixpkgs:
#                              nix run .#check-aliases -- [--offline] [--help]
#                              (run from the repo root; see README.md)
{
  lib,
  runCommand,
  writeShellApplication,
  python3,
  flatpak,
  gnupg,
}:
let
  permissions = lib.importJSON ./flathub-permissions.json;
  runtimes = lib.importJSON ./flathub-runtimes.json;
  desktopIndex = lib.importJSON ./desktop-id-index.json;
  meta' = lib.importJSON ./flathub-permissions.meta.json;

  appIdForDesktopId =
    id:
    let
      d = if lib.hasSuffix ".desktop" id then id else "${id}.desktop";
      direct = desktopIndex.byDesktopId.${d} or null;
      stem = lib.removeSuffix ".desktop" d;
      # Flatpak exports any desktop file whose name is prefixed by the app id
      # (e.g. org.libreoffice.LibreOffice.writer.desktop); fall back to the
      # longest app id that is a dotted prefix of the desktop id.
      prefixes = lib.filter (a: lib.hasPrefix "${a}." stem) (lib.attrNames permissions);
      longest = lib.foldl' (
        acc: a: if acc == null || lib.stringLength a > lib.stringLength acc then a else acc
      ) null prefixes;
    in
    if direct != null then
      direct
    else if permissions ? ${stem} then
      stem
    else
      longest;

  # db/check_aliases.py with what it imports; it reads the checkout it runs in.
  checkAliasesSrc = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ./check_aliases.py
      ./scrape.py
      ./gvariant.py
      # all of it: appid.py and context.py import other modules of it
      (lib.fileset.fileFilter (f: f.hasExt "py") ../lib/mkprofile/flatnix_mkprofile)
      # context.py reads them (the escape bus names and locations, the shared lists)
      ../lib/data/escape-bus-names.json
      ../lib/data/host-exec-locations.json
      ../lib/data/shared-lists.json
    ];
  };
  checkAliases = writeShellApplication {
    name = "flatnix-check-aliases";
    runtimeInputs = [ (python3.withPackages (ps: [ ps.brotli ])) ];
    text = ''
      exec python3 -I -B ${checkAliasesSrc}/db/check_aliases.py "$@"
    '';
  };

  update = writeShellApplication {
    name = "flathub-db-update";
    runtimeInputs = [
      # PyGObject: --check-glib (tests/check_glib.py)
      (python3.withPackages (ps: [ ps.pygobject3 ]))
      flatpak
      # gpgv: scrape.py verifies the summary's signature (db/flathub.gpg)
      gnupg
    ];
    text = ''
      dir="''${1:-db}"
      if [ ! -f "$dir/scrape.py" ]; then
        echo "usage: flathub-db-update [path/to/flatnix/db] [--validate] [--check-glib] [-- scrape.py args]  (writable checkout)" >&2
        exit 2
      fi
      shift || true
      exec bash "$dir/update.sh" "$@"
    '';
  };
in
runCommand "flatnix-flathub-db-${builtins.substring 0 10 meta'.generated}"
  {
    passthru = {
      inherit
        permissions
        runtimes
        desktopIndex
        meta'
        appIdForDesktopId
        update
        checkAliases
        ;
      lookup = appId: permissions.${appId} or null;
    };
    meta = {
      description = "Flathub-derived per-app sandbox permissions for flatnix";
      homepage = "https://github.com/WitteShadovv/flatnix";
      # No `license`: the data is derived from Flathub's per-app manifests
      # and upstream AppStream metainfo, and no single licence covers them
      # ("Licensing" in db/README.md; REUSE.toml names it
      # LicenseRef-Flathub-data, LICENSES/LicenseRef-Flathub-data.txt).
      platforms = lib.platforms.linux;
    };
  }
  ''
    mkdir -p $out/share/flatnix
    cp ${./flathub-permissions.json} $out/share/flatnix/flathub-permissions.json
    cp ${./flathub-runtimes.json} $out/share/flatnix/flathub-runtimes.json
    cp ${./desktop-id-index.json} $out/share/flatnix/desktop-id-index.json
    cp ${./flathub-permissions.meta.json} $out/share/flatnix/flathub-permissions.meta.json
  ''
