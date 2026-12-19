#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Refresh the flatnix Flathub permission database in this directory.
#
#   ./update.sh                # scrape (x86_64 + aarch64) and replace the JSON files
#   ./update.sh --validate     # ... cross-check with `flatpak remote-info` first: every
#                              #     app added or changed since the checked-in files, and
#                              #     a fixed and a random sample
#   ./update.sh --check-glib   # ... cross-check EVERY app with GLib (PyGObject; via nix-shell if needed)
#
#   --validate-max N    refuse more than N changed app refs (default 2000;
#                       0: no limit). More than that means a broken
#                       previous database or a long gap since the last refresh.
#   --validate-batch N  app refs per validate.py run (default 250)
#
# Extra arguments after `--` are passed to scrape.py, e.g.
#   ./update.sh -- --arch x86_64 --no-subsets
#
# The new files are generated into a staging directory; they replace the
# checked-in files only if scrape.py succeeded (it refuses to emit an empty or
# partial DB: a summary whose signature by Flathub's pinned key does not
# verify, unknown arch, < --min-apps apps, any download/decoding error) AND
# every requested check passed. On any failure the old files are untouched.
#
# Needs python3 (stdlib) and gpgv (GnuPG); whichever is not on PATH is pulled
# in via nix. Validation additionally needs `flatpak`; it uses a throwaway
# FLATPAK_USER_DIR and never touches the real flatpak installations.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
validate=0
validate_max=2000
validate_batch=250
check_glib=0
scrape_args=()
number() {
  case "$2" in
    '' | *[!0-9]*) echo "$1 needs a number, not '$2'" >&2; exit 2 ;;
  esac
}
while [ $# -gt 0 ]; do
  case "$1" in
    --validate) validate=1 ;;
    --validate-max) number "$1" "${2-}"; validate_max=$2; shift ;;
    --validate-batch) number "$1" "${2-}"; validate_batch=$2; shift ;;
    --check-glib) check_glib=1 ;;
    --) shift; scrape_args+=("$@"); break ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

[ "$validate_batch" -gt 0 ] || { echo "--validate-batch must be at least 1" >&2; exit 2; }

need=()
command -v python3 >/dev/null 2>&1 || need+=(nixpkgs#python3)
command -v gpgv >/dev/null 2>&1 || need+=(nixpkgs#gnupg)
py=(python3)
if [ ${#need[@]} -gt 0 ]; then
  py=(nix shell "${need[@]}" --command python3)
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

  # Every app added, or whose permissions or commit changed, since the
  # checked-in database (db/changes.py: the pull request lists the same
  # diff), on each arch where it changed. --allow-stale: an app that
  # Flathub updated again after the scrape cannot be compared, and is
  # reported, not failed.
  "${py[@]}" -I -B "$here/changes.py" targets "$here" "$stage" > "$stage/validate-targets"
  total=$(wc -l < "$stage/validate-targets")
  if [ "$validate_max" -gt 0 ] && [ "$total" -gt "$validate_max" ]; then
    echo "error: $total app refs were added or changed since the checked-in database," \
      "more than --validate-max $validate_max. Check that the previous database is sound," \
      "then validate them all with --validate-max $total. Nothing written." >&2
    exit 1
  fi
  echo "validating $total added or changed app refs" >&2
  mapfile -t arches < <(cut -d' ' -f1 "$stage/validate-targets" | sort -u)
  for arch in "${arches[@]}"; do
    mapfile -t apps < <(awk -v a="$arch" '$1 == a { print $2 }' "$stage/validate-targets")
    for ((i = 0; i < ${#apps[@]}; i += validate_batch)); do
      "${py[@]}" -I -B "$here/tests/validate.py" --db "$stage/flathub-permissions.json" \
        --flatpak-user-dir "$fpdir" --arch "$arch" --allow-stale \
        "${apps[@]:i:validate_batch}"
    done
  done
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
