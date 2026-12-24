#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Regenerate the flatnix logo and social preview from docs/media/src/.
# Tools come from this flake's pinned nixpkgs: resvg (with usvg) and the
# Inter font, so the output does not depend on the fonts of this machine.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)

bin=$(nix build --no-link --print-out-paths --inputs-from "$repo" nixpkgs#resvg)/bin
fonts=$(nix build --no-link --print-out-paths --inputs-from "$repo" nixpkgs#inter)/share/fonts
font_args=(--skip-system-fonts --use-fonts-dir "$fonts")

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# Theme name, ink (the name and the letters ro), accent (the colon).
while read -r theme ink accent; do
  sed -e "s/INK/$ink/g" -e "s/ACCENT/$accent/g" "$here/src/logo.svg" >"$tmp/logo-$theme.svg"
  # usvg turns the text into paths, so the SVG looks the same without Inter.
  "$bin/usvg" "${font_args[@]}" "$tmp/logo-$theme.svg" "$here/logo-$theme.svg"
  # The mark alone, as drawn for 16 px.
  sed -e "s/INK/$ink/g" -e "s/ACCENT/$accent/g" "$here/src/mark-16.svg" >"$tmp/mark-16-$theme.svg"
  "$bin/usvg" "$tmp/mark-16-$theme.svg" "$here/mark-16-$theme.svg"
done <<'THEMES'
light #10201F #0E7C72
dark #F1F5F4 #4FC2B4
THEMES

"$bin/resvg" "${font_args[@]}" "$here/src/social-preview.svg" "$here/social-preview.png"

ls -l "$here"/logo-*.svg "$here"/mark-16-*.svg "$here"/social-preview.png
