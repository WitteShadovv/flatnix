# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix-build-check (Python, stdlib only): checks each finished wrapper
# without the builder's code (docs/security-core.md, section 3.10).
# flatnix-checked-wrap is the `builder` of every wrapper: it runs
# `flatnix-mkprofile wrap` and then the check, so that a mistake in the
# builder cannot skip the check.
{
  lib,
  runCommand,
  python3,
  runtimeShell,
}:
runCommand "flatnix-build-check"
  {
    meta = {
      description = "Checks that a finished flatnix wrapper starts everything through the launcher";
      homepage = "https://github.com/WitteShadovv/flatnix";
      license = lib.licenses.gpl3Plus;
      mainProgram = "flatnix-build-check";
      platforms = lib.platforms.linux;
    };
  }
  ''
    mkdir -p $out/bin
    { echo "#!${python3}/bin/python3 -IB"; cat ${./flatnix_build_check.py}; } > $out/bin/flatnix-build-check
    chmod 555 $out/bin/flatnix-build-check
    cat > $out/bin/flatnix-checked-wrap <<EOF
    #!${runtimeShell} -e
    # usage: flatnix-checked-wrap <flatnix-mkprofile> warning|error
    "\$1" wrap --manifest manifest.json
    $out/bin/flatnix-build-check "\$NIX_ATTRS_JSON_FILE" manifest.json --findings "\$2"
    EOF
    chmod 555 $out/bin/flatnix-checked-wrap
    # a syntax error fails here, not in every wrapper
    ${python3}/bin/python3 -IB -c 'import ast, sys; ast.parse(open(sys.argv[1]).read())' $out/bin/flatnix-build-check
  ''
