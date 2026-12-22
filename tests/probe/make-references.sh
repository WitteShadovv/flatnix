#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Regenerate reference/: run the probe on the host, under plain bwrap, under
# real Flatpak and under flatnix, scrub, and store compare.py output.
#
# usage: make-references.sh [--flatnix APP_ID=PROFILE.json|WRAPPED_PKG]... APP_ID[@RUNTIME_REF]...
#   e.g. make-references.sh --flatnix org.gnome.Calculator=/nix/store/...-gnome-calculator-51.1 \
#          org.gnome.Calculator@org.freedesktop.Platform//24.08
#
# Everything runs inside controlled-env.sh (re-executes itself there), so no
# capture sees the real desktop session. Flatpak apps are looked up with
# FLATPAK_USER_DIR (use a throwaway installation; see parity.sh). APP@RUNTIME
# adds --runtime=RUNTIME to `flatpak run`. --flatnix runs the probe through
# flatnix-run-probe with that app's generated profile (run-flatnix.sh).
#
# Output (reference/, old *.json and compare-*.txt are deleted first):
#   host.json, bwrap-plain.json, flatpak-<app>.json, flatnix-<app>.json
#   compare-flatpak-vs-flatnix-<app>.txt   MORE PERMISSIVE = flatnix grants more
#   compare-flatnix-vs-flatpak-<app>.txt   MORE PERMISSIVE = Flatpak grants more
#   compare-bwrap-plain-vs-flatpak-<app>.txt
#
# Privacy gate: the scrubbed files are grepped for the user name, home path
# and hostname, plus every word in $REFERENCE_FORBID (comma separated, e.g. names
# of software you run that must not leak). Any hit fails the run and
# reference/ is left without the offending files.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)

if [[ -z "${CONTROLLED_ENV:-}" ]]; then
  export PROBE=${PROBE:-$("$here/build.sh")}
  # carry the privacy word list and output dir into the env -i session
  exec "$here/controlled-env.sh" env REFERENCE_FORBID="${REFERENCE_FORBID:-}" \
    REFERENCE_DIR="${REFERENCE_DIR:-$here/reference}" "$0" "$@"
fi

out=${REFERENCE_DIR:-$here/reference}
declare -A flatnix=()
specs=()
while [[ $# -gt 0 ]]; do
  case $1 in
    --flatnix) flatnix[${2%%=*}]=${2#*=}; shift 2 ;;
    --flatnix=*) a=${1#--flatnix=}; flatnix[${a%%=*}]=${a#*=}; shift ;;
    *) specs+=("$1"); shift ;;
  esac
done

raw=$(mktemp -d "${TMPDIR:-/tmp}/probe-raw.XXXXXX")
"$here/run-host.sh" > "$raw/host.json"
"$here/run-bwrap.sh" > "$raw/bwrap-plain.json"
apps=()
for spec in "${specs[@]}"; do
  app=${spec%%@*} rt=
  [[ "$spec" == *@* ]] && rt=--runtime=${spec#*@}
  apps+=("$app")
  echo "== flatpak $app" >&2
  timeout 120 "$here/run-flatpak.sh" "$app" ${rt:+"$rt"} > "$raw/flatpak-$app.json"
  if [[ -n "${flatnix[$app]:-}" ]]; then
    echo "== flatnix $app" >&2
    timeout 120 "$here/run-flatnix.sh" "${flatnix[$app]}" "$app" > "$raw/flatnix-$app.json"
  fi
done

mkdir -p "$out"
rm -f "$out"/*.json "$out"/compare-*.txt
subj=()
for app in "${apps[@]}"; do subj+=(--subject "$app"); done
python3 -I "$here/scrub.py" ${subj[@]+"${subj[@]}"} --scratch "$raw" "$out" "$raw"/*.json

cd "$out"
for app in "${apps[@]}"; do
  python3 -I "$here/compare.py" --host host.json bwrap-plain.json "flatpak-$app.json" > "compare-bwrap-plain-vs-flatpak-$app.txt"
  if [[ -f "flatnix-$app.json" ]]; then
    python3 -I "$here/compare.py" --host host.json "flatpak-$app.json" "flatnix-$app.json" > "compare-flatpak-vs-flatnix-$app.txt"
    python3 -I "$here/compare.py" --host host.json "flatnix-$app.json" "flatpak-$app.json" > "compare-flatnix-vs-flatpak-$app.txt"
  fi
done

# privacy gate
words=("$(id -un)" "$(uname -n)" "$(python3 -I -c 'import os, pwd; print(pwd.getpwuid(os.getuid()).pw_dir)')")
IFS=, read -r -a extra <<< "${REFERENCE_FORBID:-}"
bad=0
for w in "${words[@]}" ${extra[@]+"${extra[@]}"}; do
  [[ -n "$w" ]] || continue
  if hits=$(grep -rliF -- "$w" . 2>/dev/null); then
    echo "privacy gate: '$w' found in: $hits" >&2
    bad=1
  fi
done
if [[ $bad -ne 0 ]]; then
  rm -f ./*.json ./compare-*.txt
  echo "privacy gate failed; references removed" >&2
  exit 1
fi
rm -rf "$raw"
# the launcher these flatnix captures were taken with (launcher_stamp.py
# --check: CI warns once launcher/src changes after them)
if [[ ${#flatnix[@]} -gt 0 && "$out" == "$here/reference" ]]; then
  python3 -I "$here/launcher_stamp.py" --write
fi
ls -l "$out" >&2
