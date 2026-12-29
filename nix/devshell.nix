# SPDX-License-Identifier: GPL-3.0-or-later
#
# The development shell: every linter, formatter and test runner the
# justfile, the pre-commit hooks and CI use. flake.nix exposes it as
# devShells.<system>.default; direnv enters it on cd (.envrc).
#
#   nix develop            # or: direnv allow
#   just                   # lists the tasks
{ pkgs }:
let
  # Python (lib/mkprofile, db, tests); jsonschema for the schema tests,
  # PyGObject for the tests that check against GLib itself; brotli for
  # the alias checker's packages.json.br reader (db/tests/test_check_aliases.py).
  python = pkgs.python3.withPackages (ps: [
    ps.brotli
    ps.jsonschema
    ps.pygobject3
  ]);
in
pkgs.mkShell {
  packages = with pkgs; [
    # First, so that its python3 comes before the bare one pre-commit
    # brings along.
    python

    git
    just
    pre-commit

    # Nix
    nixfmt
    deadnix
    statix

    ruff
    check-jsonschema

    # Rust (launcher/)
    rustc
    cargo
    clippy
    rustfmt
    rust-analyzer
    pkg-config
    # libglib: the fuzz crate's differential tests (launcher/fuzz, feature glib)
    glib

    # C (seccomp/, tests/probe): clang-format
    clang-tools

    # Shell, GitHub Actions, JSON
    shellcheck
    actionlint
    zizmor
    jq

    # Licensing: REUSE.toml, LICENSES/ (`just hygiene`)
    reuse

    # GNU time: peak memory of an evaluation (scripts/eval-cost)
    time

    # Runtime tools for the unit tests (seccomp/tests/run.sh,
    # db/tests/test_provenance.py) and manual runs
    bubblewrap
    xdg-dbus-proxy
    gnupg
    # unshare for the launcher tests: with nss_wrapper preloaded, the one of
    # another distribution may not start (its glibc is too old)
    util-linux
  ];

  # pre-commit's wrapper puts its own python3 first on PATH again for the
  # hooks it runs: scripts/check-changed (the pre-push gate) puts this one
  # back in front.
  FLATNIX_PYTHON_BIN = "${python}/bin";

  # The launcher tests give the launcher a user database entry with their
  # own home directory through nss_wrapper (launcher/tests/common/mod.rs
  # passwd_home): the runtime override directory is below that home.
  FLATNIX_TEST_NSS_WRAPPER = "${pkgs.nss_wrapper}/lib/libnss_wrapper.so";

  # Some launcher tests start a real sandbox (`just unit`).
  FLATNIX_TEST_BWRAP = "${pkgs.bubblewrap}/bin/bwrap";

  # A fresh clone has no git hooks: install them on first entry. Not in CI
  # (GitHub Actions sets CI=true): installing them clones and pip-installs the
  # hook environments, which the lint job does not need.
  shellHook = ''
    if [ -z "''${CI:-}" ] && git rev-parse --git-dir >/dev/null 2>&1; then
      hooks_dir="$(git rev-parse --git-path hooks)"
      if [ ! -x "$hooks_dir/pre-commit" ] \
        || [ ! -x "$hooks_dir/pre-push" ] \
        || [ ! -x "$hooks_dir/commit-msg" ]; then
        pre-commit install --install-hooks \
          --hook-type pre-commit \
          --hook-type pre-push \
          --hook-type commit-msg
      fi
      git config commit.template .gitmessage
    fi
  '';
}
