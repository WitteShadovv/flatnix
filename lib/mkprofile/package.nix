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
  src = lib.fileset.toSource {
    root = ./.;
    fileset = ./flatnix_mkprofile;
  };
in
runCommand "flatnix-mkprofile-0.1.0"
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
    cp -r ${src}/flatnix_mkprofile $out/lib/flatnix-mkprofile/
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
  ''
