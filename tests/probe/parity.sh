#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Parity experiment: the same app under real Flatpak (Flathub build, its own
# metadata) and under flatnix (nixpkgs build, wrapped, profile generated from
# the Flathub permission DB), probed in the same controlled session and
# compared in both directions. Results go to reference/ (see
# make-references.sh); PARITY.md discusses them.
#
# usage: parity.sh
#
# Everything runs in a VM (parity.nix), which installs the Flathub apps. It
# needs KVM, 6 GB of disk in $PARITY_BASE (default /var/tmp) and a network
# connection. Nothing is installed on this system, and no window opens.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)

driver=$(nix build --no-link --print-out-paths --impure -f "$here/parity.nix" --argstr flake "git+file://$repo" driver)
work=$(mktemp -d "${PARITY_BASE:-/var/tmp}/flatnix-parity.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/out"
env -u DISPLAY -u WAYLAND_DISPLAY TMPDIR="$work" XDG_RUNTIME_DIR="$work" \
  "$driver/bin/nixos-test-driver" -o "$work/out"
[[ -s "$work/out/reference/host.json" ]] || { echo "parity.sh: the VM left no captures" >&2; exit 1; }
rm -f "$here"/reference/*.json "$here"/reference/compare-*.txt
cp "$work"/out/reference/* "$here/reference/"
python3 -I "$here/launcher_stamp.py" --write
