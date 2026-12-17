# SPDX-License-Identifier: GPL-3.0-or-later
#
# The development shell: every linter, formatter and test runner the
# justfile, the pre-commit hooks and CI use. flake.nix exposes it as
# devShells.<system>.default; direnv enters it on cd (.envrc).
#
#   nix develop            # or: direnv allow
#   just                   # lists the tasks
{ pkgs }:
pkgs.mkShell {
  packages = with pkgs; [
    git
    just
    pre-commit

    # Nix
    nixfmt
    deadnix
    statix

    # Python (lib/mkprofile, db, tests); jsonschema for the schema tests,
    # PyGObject for the tests that check against GLib itself
    ruff
    (python3.withPackages (ps: [
      ps.jsonschema
      ps.pygobject3
    ]))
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

    # Runtime tools for the unit tests (seccomp/tests/run.sh) and manual runs
    bubblewrap
    xdg-dbus-proxy
  ];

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
