# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix-run, flatnix-spawn, flatpak-shim, flatnix (+ the flatnix-profile-tool debug binary),
# docs/interfaces.md 1.
# `withProbeHook = true` builds `flatnix-run-probe` (honours FLATNIX_PROBE;
# tests only, never the module default).
# `seccompFilters` (the flake passes its seccomp-filters): a filters
# directory for the tests that run whole dry-run launches
# (launcher/tests/run_refusals_cli.rs); without it they print SKIPPED
# and pass (CONTRIBUTING.md, "Tests"). `requireSeccompFilters = true` (the
# flake sets it) makes them fail instead when `seccompFilters` is missing,
# so that a build which stopped passing the filters does not skip them.
# The dry-run launches and the runtime-override tests also need
# nss_wrapper (FLATNIX_TEST_NSS_WRAPPER, set in preCheck below).
{
  lib,
  rustPlatform,
  nss_wrapper,
  withProbeHook ? false,
  seccompFilters ? null,
  requireSeccompFilters ? false,
}:

let
  # The unit tests read ../docs/examples/*.profile.json (the normative
  # example profiles) and ../tests/fixtures/flatpak-vectors.json (the
  # parser vectors shared with the Python builder) and
  # ../tests/fixtures/size-format.json and
  # ../tests/fixtures/bind-destinations.json (the size formatter's cases and
  # the extraBinds destinations, shared likewise), and the crate embeds
  # ../lib/data/escape-bus-names.json and ../lib/data/shared-lists.json
  # (shared with lib/mkprofile); a test reads ./profile.schema.json. So the
  # source is the repository root restricted to what the crate needs.
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ./Cargo.toml
      ./Cargo.lock
      ./profile.schema.json
      ./src
      ./tests
      ../docs/examples
      ../tests/fixtures/flatpak-vectors.json
      ../tests/fixtures/size-format.json
      ../tests/fixtures/bind-destinations.json
      ../lib/data/escape-bus-names.json
      ../lib/data/shared-lists.json
    ];
  };
in
rustPlatform.buildRustPackage {
  pname = if withProbeHook then "flatnix-run-probe" else "flatnix-run";
  # the project version (VERSION; Cargo.toml keeps a copy that
  # scripts/version.py checks)
  version = lib.fileContents ../VERSION;

  inherit src;
  cargoRoot = "launcher";
  buildAndTestSubdir = "launcher";
  cargoLock.lockFile = ./Cargo.lock;

  buildFeatures = lib.optional withProbeHook "probe-hook";
  checkFeatures = lib.optional withProbeHook "probe-hook";

  doCheck = true;
  # nss_wrapper gives the launcher under test a user database entry with
  # the test's home directory (launcher/tests/common/mod.rs passwd_home):
  # the runtime override directory is below that home, whatever $HOME says.
  preCheck = ''
    export FLATNIX_TEST_NSS_WRAPPER=${nss_wrapper}/lib/libnss_wrapper.so
  ''
  + lib.optionalString (seccompFilters != null) ''
    export FLATNIX_TEST_SECCOMP_FILTERS=${seccompFilters}
  ''
  + lib.optionalString requireSeccompFilters ''
    export FLATNIX_TEST_REQUIRE_SECCOMP_FILTERS=1
  '';

  passthru = {
    inherit withProbeHook;
  };

  meta = {
    description = "Bubblewrap launcher for Nix-installed applications, built like flatpak run";
    homepage = "https://github.com/WitteShadovv/flatnix";
    license = lib.licenses.gpl3Plus;
    platforms = lib.platforms.linux;
    mainProgram = "flatnix-run";
  };
}
