#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
#
# Build the static probe without needing a root flake. Prints the binary path.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$(nix build --no-link --print-out-paths --impure --expr "
  (builtins.getFlake \"nixpkgs\").legacyPackages.\${builtins.currentSystem}.pkgsStatic.callPackage $here/package.nix { }")
echo "$out/bin/probe"
