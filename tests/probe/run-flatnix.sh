#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
#
# (d) Run the probe through the real flatnix launcher, with an app's generated
# profile (docs/interfaces.md 2.4, probe hook).
#
# usage: run-flatnix.sh PROFILE.json|WRAPPED_PKG [APP_ID] > report.json
#        run-flatnix.sh --raw CMD [ARGS...] > report.json
#
# PROFILE.json   a profile written by the wrapper builder
# WRAPPED_PKG    a wrapPackage output; its share/flatnix/<appId>.profile.json is
#                used (APP_ID picks one when the package has several groups)
#
# The launcher must be a probe-hook build (`flatnix-run-probe`, Cargo feature
# `probe-hook`): $FLATNIX_RUN, else `nix build <repo>#flatnix-run-probe` with
# <repo> = $FLATNIX_REPO or this checkout (as a path: flake, so untracked
# files are seen). A normal flatnix-run refuses the probe as command (exit 125).
#
# How: the static probe is copied alone into a fresh directory D and the
# launcher is run as
#   FLATNIX_PROBE=D/probe FLATNIX_PROBE_DIR=D flatnix-run --profile P -- D/probe --pretty
# The hook adds `--ro-bind D D` (not recorded in /.flatpak-info), accepts
# exactly D/probe as the command and passes PROBE_* through. This is the
# flatnix twin of run-flatpak.sh's `--filesystem=D:ro --command=D/probe`.
# Without a probe-hook build, a profile that lists PROBE_* in
# options.extraEnvPassthrough and has the probe in its closure works too:
# use --raw.
#
# --raw: launcher-agnostic mode. Every occurrence of these tokens in CMD/ARGS
# is substituted, and PROBE_*, FLATNIX_PROBE and FLATNIX_PROBE_DIR are exported:
#   {probe}      absolute path of the staged static probe binary
#   {probedir}   directory containing only the probe (bind it read-only)
#   {hostns}     output of `probe --host-ns` on the host
set -euo pipefail
. "$(dirname "$0")/lib.sh"
[[ $# -ge 1 ]] || { sed -n '2,32p' "$0" >&2; exit 2; }

probe=$(probe_bin)
dir=$(stage_probe "$probe")
start_host_listener
trap 'kill "$LISTENER_PID" 2>/dev/null || true; rm -rf "$dir"' EXIT
PROBE_HOST_NS=$("$probe" --host-ns)
export PROBE_HOST_NS FLATNIX_PROBE="$dir/probe" FLATNIX_PROBE_DIR="$dir"

if [[ "$1" == --raw ]]; then
  shift
  export PROBE_LABEL="${PROBE_LABEL:-flatnix}"
  args=()
  for a in "$@"; do
    a=${a//\{probedir\}/$dir}
    a=${a//\{probe\}/$dir/probe}
    a=${a//\{hostns\}/$PROBE_HOST_NS}
    args+=("$a")
  done
  "${args[@]}"
  exit
fi

target=$1 app=${2:-}
if [[ -d "$target" ]]; then
  shopt -s nullglob
  profiles=("$target"/share/flatnix/*.profile.json)
  [[ -n "$app" ]] && profiles=("$target/share/flatnix/$app.profile.json")
  if [[ ${#profiles[@]} -ne 1 || ! -f "${profiles[0]}" ]]; then
    echo "error: need exactly one profile in $target/share/flatnix (pass APP_ID); found: ${profiles[*]-none}" >&2
    exit 2
  fi
  profile=${profiles[0]}
else
  profile=$target
fi
[[ -f "$profile" ]] || { echo "error: no profile $profile" >&2; exit 2; }
app=$(basename "$profile" .profile.json)

if [[ -z "${FLATNIX_RUN:-}" ]]; then
  repo=${FLATNIX_REPO:-$(cd "$PROBE_HERE/../.." && pwd)}
  FLATNIX_RUN=$(nix build --no-link --print-out-paths "path:$repo#flatnix-run-probe")/bin/flatnix-run
fi
[[ -d "$FLATNIX_RUN" ]] && FLATNIX_RUN=$FLATNIX_RUN/bin/flatnix-run

export PROBE_LABEL="${PROBE_LABEL:-flatnix:$app}"
"$FLATNIX_RUN" --profile "$profile" -- "$dir/probe" --pretty
