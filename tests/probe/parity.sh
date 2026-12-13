#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
#
# Parity experiment: the same app under real Flatpak (Flathub build, its own
# metadata) and under flatnix (nixpkgs build, wrapped, profile generated from
# the Flathub permission DB), probed in the same controlled session and
# compared in both directions. Results go to reference/ (see
# make-references.sh); PARITY.md discusses them.
#
# usage: parity.sh [APP_ID...]     (default: every app in parity.nix)
#
# Flathub apps are installed --user --no-deps into a throwaway
# FLATPAK_USER_DIR (created under $PARITY_BASE, default /var/tmp, and deleted
# at the end). The probe is static, and permissions come from the app's
# metadata, not from its runtime, so all apps run with one small runtime
# (--runtime=$PARITY_RUNTIME, default org.freedesktop.Platform//24.08).
# PARITY_RUNTIME_FROM=DIR symlinks that runtime from an existing Flatpak
# installation DIR (read-only use) instead of downloading it.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
runtime=${PARITY_RUNTIME:-org.freedesktop.Platform//24.08}

if [[ $# -eq 0 ]]; then
  list=$(nix eval --impure --raw --expr "let a = import $here/parity.nix { flake = \"path:$repo\"; }; \
    in builtins.concatStringsSep \" \" (builtins.filter (n: n != \"flatnix-run-probe\") (builtins.attrNames a))")
  read -r -a apps <<< "$list"
else
  apps=("$@")
fi
[[ ${#apps[@]} -gt 0 ]] || { echo "parity.sh: no apps" >&2; exit 1; }

build() { nix build --no-link --print-out-paths --impure -f "$here/parity.nix" --argstr flake "path:$repo" "\"$1\"^out"; }
FLATNIX_RUN=$(build flatnix-run-probe)/bin/flatnix-run
export FLATNIX_RUN
fl=()
for a in "${apps[@]}"; do fl+=(--flatnix "$a=$(build "$a")"); done

work=$(mktemp -d "${PARITY_BASE:-/var/tmp}/flatnix-parity.XXXXXX")
trap 'chmod -R u+w "$work" 2>/dev/null; rm -rf "$work"' EXIT
export FLATPAK_USER_DIR=$work/flatpak
mkdir -p "$FLATPAK_USER_DIR"
flatpak --user remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
rname=${runtime%%//*} rbranch=${runtime#*//}
if [[ -n "${PARITY_RUNTIME_FROM:-}" ]]; then
  mkdir -p "$FLATPAK_USER_DIR/runtime"
  ln -s "$PARITY_RUNTIME_FROM/runtime/$rname" "$FLATPAK_USER_DIR/runtime/$rname"
else
  flatpak --user install -y --noninteractive --no-related flathub "runtime/$rname/x86_64/$rbranch"
fi
flatpak --user install -y --noninteractive --no-deps --no-related flathub "${apps[@]}"

specs=()
for a in "${apps[@]}"; do specs+=("$a@$runtime"); done
"$here/make-references.sh" "${fl[@]}" "${specs[@]}"
