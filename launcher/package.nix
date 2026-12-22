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
{
  lib,
  rustPlatform,
  withProbeHook ? false,
  seccompFilters ? null,
  requireSeccompFilters ? false,
}:

let
  # The unit tests read ../docs/examples/*.profile.json (the normative
  # example profiles) and ../tests/fixtures/flatpak-vectors.json (the
  # parser vectors shared with the Python builder) and
  # ../tests/fixtures/size-format.json (the size formatter's cases, shared
  # likewise), and the crate embeds
  # ../lib/data/escape-bus-names.json (shared with lib/mkprofile), so the
  # source is the repository root restricted to what the crate needs.
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ./Cargo.toml
      ./Cargo.lock
      ./src
      ./tests
      ../docs/examples
      ../tests/fixtures/flatpak-vectors.json
      ../tests/fixtures/size-format.json
      ../lib/data/escape-bus-names.json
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
  preCheck =
    lib.optionalString (seccompFilters != null) ''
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
