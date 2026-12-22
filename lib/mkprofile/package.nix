# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix-mkprofile (Python, stdlib only): the builder of every flatnix
# wrapper derivation (docs/interfaces.md section 3). It is used directly as
# `builder` of a structured-attrs derivation, so the script needs nothing
# but python3 at build time.
{
  lib,
  runCommand,
  python3,
}:
let
  # the project version (VERSION; flatnix_mkprofile/__init__.py keeps a
  # copy that scripts/version.py checks)
  version = lib.fileContents ../../VERSION;
  # the module, and the curated data it reads at build time (also read by
  # the launcher, launcher/src/profile.rs)
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ./flatnix_mkprofile
      ../data/escape-bus-names.json
      # host-escape locations (context.py PERSIST_LOCATIONS)
      ../data/host-exec-locations.json
      # strictness = "narrowed" (narrowing.py)
      ../data/narrowing.json
    ];
  };
in
runCommand "flatnix-mkprofile-${version}"
  {
    passthru = {
      inherit python3;
      schema = ../../launcher/profile.schema.json;
    };
    meta = {
      description = "Build-time wrapper and profile generator for flatnix";
      homepage = "https://github.com/WitteShadovv/flatnix";
      license = lib.licenses.gpl3Plus;
      mainProgram = "flatnix-mkprofile";
      platforms = lib.platforms.linux;
    };
  }
  ''
    mkdir -p $out/bin $out/lib/flatnix-mkprofile
    cp -r ${src}/mkprofile/flatnix_mkprofile $out/lib/flatnix-mkprofile/
    chmod u+w $out/lib/flatnix-mkprofile/flatnix_mkprofile
    mkdir $out/lib/flatnix-mkprofile/flatnix_mkprofile/data
    cp ${src}/data/escape-bus-names.json ${src}/data/host-exec-locations.json \
      ${src}/data/narrowing.json \
      $out/lib/flatnix-mkprofile/flatnix_mkprofile/data/
    cat > $out/bin/flatnix-mkprofile <<EOF
    #!${python3}/bin/python3 -IB
    import sys
    sys.path.insert(0, "$out/lib/flatnix-mkprofile")
    from flatnix_mkprofile.cli import main
    sys.exit(main())
    EOF
    chmod 555 $out/bin/flatnix-mkprofile
    # byte-compile check (syntax errors fail the build)
    ${python3}/bin/python3 -IB -c 'import sys; sys.path.insert(0, "'$out'/lib/flatnix-mkprofile"); import flatnix_mkprofile.cli'
    # the narrowing table parses and names only known grants (narrowing.validate)
    ${python3}/bin/python3 -IB -c 'import sys; sys.path.insert(0, "'$out'/lib/flatnix-mkprofile"); from flatnix_mkprofile import narrowing; narrowing.load()'
  ''
