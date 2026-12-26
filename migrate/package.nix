# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix-migrate (Python, stdlib only): copies existing host data of an app
# into its flatnix directory ~/.var/app/<appId> (docs/configuration.md,
# "Moving existing app data"). The modules install it with the app indexes of
# their configuration; `indexes` are read in order and must resolve into the
# store. So must the lists of apps that a launcher fetches at their first
# start (`deferred`, modules/app-index.nix). `nixInstantiate` evaluates where
# their wrappers are.
{
  lib,
  runCommand,
  python3,
  indexes ? [ "/etc/flatnix/apps.json" ],
  deferred ? [ "/etc/flatnix/deferred-apps.json" ],
  nixInstantiate ? "/run/current-system/sw/bin/nix-instantiate",
}:
let
  # the project version (VERSION; flatnix_migrate.py keeps a copy that
  # scripts/version.py checks)
  version = lib.fileContents ../VERSION;
  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [
      ./flatnix_migrate.py
      ./tests/test_migrate.py
    ];
  };
in
runCommand "flatnix-migrate-${version}"
  {
    config = builtins.toJSON {
      inherit indexes deferred nixInstantiate;
      inherit (builtins) storeDir;
    };
    passAsFile = [ "config" ];
    nativeBuildInputs = [ python3 ];
    passthru = {
      inherit indexes deferred;
      # never wrapped by the flatnix package hooks (no desktop entry anyway)
      flatnixSkip = true;
    };
    meta = {
      description = "Copy existing app data into the flatnix per-app directory (~/.var/app/<appId>)";
      homepage = "https://github.com/WitteShadovv/flatnix";
      license = lib.licenses.gpl3Plus;
      mainProgram = "flatnix-migrate";
      platforms = lib.platforms.linux;
    };
  }
  ''
    mkdir -p $out/bin $out/lib/flatnix-migrate $out/share/flatnix-migrate
    cp ${src}/flatnix_migrate.py $out/lib/flatnix-migrate/
    cp "$configPath" $out/share/flatnix-migrate/config.json
    cat > $out/bin/flatnix-migrate <<EOF
    #!${python3}/bin/python3 -IB
    import sys
    sys.path.insert(0, "$out/lib/flatnix-migrate")
    from flatnix_migrate import main
    sys.exit(main(["--config", "$out/share/flatnix-migrate/config.json", *sys.argv[1:]]))
    EOF
    chmod 555 $out/bin/flatnix-migrate
    # the unit and CLI tests (a fake home and store below $TMPDIR)
    HOME=$TMPDIR python3 -I -B ${src}/tests/test_migrate.py $out/lib/flatnix-migrate
    $out/bin/flatnix-migrate --help > /dev/null
    [ "$($out/bin/flatnix-migrate --version)" = "flatnix-migrate ${version}" ]
  ''
