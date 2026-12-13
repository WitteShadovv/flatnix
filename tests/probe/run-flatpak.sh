#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
#
# (c) Run the probe inside a real Flatpak sandbox of an installed app, with
# that app's own permissions (including the user's overrides).
#
# usage: run-flatpak.sh --list
#        run-flatpak.sh APP_ID [--runtime=REF] [extra flatpak-run args...] > report.json
#
# How: the static probe is copied alone into a fresh directory D, then
#   flatpak run --filesystem=D:ro --command=D/probe APP_ID
# This ADDS ONE filesystem permission (D, read-only) and a few --env=PROBE_*
# variables to the app's context. compare.py knows meta.probe_dir and drops
# D from mounts / paths / [Context] filesystems and ignores PROBE_* env vars.
#
# --runtime=REF (passed to flatpak run) is useful when the app's runtime is
# not installed: permissions come from the app metadata, not the runtime.
# Honors FLATPAK_USER_DIR, so a throwaway installation can be used (falls
# back to the default installations if APP_ID is not in it). Nothing is
# installed, and no persistent override is written.
set -euo pipefail
. "$(dirname "$0")/lib.sh"

if [[ "${1:-}" == "--list" || $# -eq 0 ]]; then
  flatpak list --app --columns=application,branch,installation
  [[ $# -eq 0 ]] && { echo "usage: $0 APP_ID [flatpak run args...]" >&2; exit 2; }
  exit 0
fi
app=$1; shift
installed() { flatpak list --app --columns=application | grep -qxF "$1"; }
if ! installed "$app"; then
  if [[ -n "${FLATPAK_USER_DIR:-}" ]] && (unset FLATPAK_USER_DIR; installed "$app"); then
    echo "note: $app not in FLATPAK_USER_DIR, using the default installations" >&2
    unset FLATPAK_USER_DIR
  else
    echo "error: $app is not an installed flatpak app (see $0 --list)" >&2
    exit 1
  fi
fi

probe=$(probe_bin)
dir=$(stage_probe "$probe")
start_host_listener
trap 'kill "$LISTENER_PID" 2>/dev/null || true; rm -rf "$dir"' EXIT
host_ns=$("$probe" --host-ns)

flatpak run \
  --filesystem="$dir:ro" \
  --command="$dir/probe" \
  --env=PROBE_HOST_NS="$host_ns" \
  --env=PROBE_HOST_TCP="$PROBE_HOST_TCP" \
  --env=PROBE_HOST_ABSTRACT="$PROBE_HOST_ABSTRACT" \
  --env=PROBE_LABEL="flatpak:$app" \
  --env=PROBE_HOST_HOME="$PROBE_HOST_HOME" \
  "$@" "$app" --pretty
