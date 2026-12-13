#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
#
# Refresh the flatnix Flathub permission database in this directory.
#
#   ./update.sh                # scrape (x86_64 + aarch64) and replace the JSON files
#   ./update.sh --validate     # ... cross-check a sample with `flatpak remote-info` first
#   ./update.sh --check-glib   # ... cross-check EVERY app with GLib (PyGObject; via nix-shell if needed)
#
# Extra arguments after `--` are passed to scrape.py, e.g.
#   ./update.sh -- --arch x86_64 --no-subsets
#
# The new files are generated into a staging directory; they replace the
# checked-in files only if scrape.py succeeded (it refuses to emit an empty or
# partial DB: unknown arch, < --min-apps apps, any download/decoding error)
# AND every requested check passed. On any failure the old files are untouched.
#
# Needs only python3 (stdlib). If python3 is not on PATH it is pulled in via nix.
# Validation additionally needs `flatpak`; it uses a throwaway FLATPAK_USER_DIR
# and never touches the real flatpak installations.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
validate=0
check_glib=0
scrape_args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --validate) validate=1 ;;
    --check-glib) check_glib=1 ;;
    --) shift; scrape_args+=("$@"); break ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

py=(python3)
if ! command -v python3 >/dev/null 2>&1; then
  py=(nix run nixpkgs#python3 --)
fi

stage="$(mktemp -d "$here/.staging.XXXXXX")"
fpdir=""
cleanup() { rm -rf "$stage"; [ -z "$fpdir" ] || rm -rf "$fpdir"; }
trap cleanup EXIT

"${py[@]}" -I -B "$here/scrape.py" --out-dir "$stage" --prev-dir "$here" "${scrape_args[@]}"

if [ "$validate" = 1 ]; then
  fpdir="$(mktemp -d -t flatnix-flatpak-XXXXXX)"
  "${py[@]}" -I -B "$here/tests/validate.py" --db "$stage/flathub-permissions.json" \
    --flatpak-user-dir "$fpdir" --random 20
fi

if [ "$check_glib" = 1 ]; then
  if python3 -c 'import gi; gi.require_version("GLib", "2.0")' >/dev/null 2>&1; then
    python3 -I -B "$here/tests/check_glib.py" --db-dir "$stage"
  else
    # shellcheck disable=SC2016
    nix shell --impure --expr \
      'with (builtins.getFlake "nixpkgs").legacyPackages.${builtins.currentSystem}; python3.withPackages (p: [ p.pygobject3 ])' \
      --command python3 -I -B "$here/tests/check_glib.py" --db-dir "$stage"
  fi
fi

for f in "$stage"/*.json; do
  mv -f "$f" "$here/$(basename "$f")"
  echo "updated $here/$(basename "$f")" >&2
done
