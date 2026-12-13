#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
#
# (a) Run the probe directly on the host (baseline, no sandbox).
# Inside controlled-env.sh it runs in a mount namespace that only swaps the
# real /tmp and /run/user/$UID for the controlled ones (lib.sh
# desktop_mask_args), so the baseline never touches the real desktop.
# usage: run-host.sh [probe args...]   (JSON on stdout)
set -euo pipefail
. "$(dirname "$0")/lib.sh"
probe=$(probe_bin)
start_host_listener
PROBE_HOST_NS=$("$probe" --host-ns)
mask=()
while IFS= read -r -d '' a; do mask+=("$a"); done < <(desktop_mask_args)
# compare.py --host ignores the masking tmpfs on /tmp when the label says so
label=host
[[ ${#mask[@]} -gt 0 ]] && label="host (masked)"
export PROBE_HOST_NS PROBE_LABEL=${PROBE_LABEL:-$label}
if [[ ${#mask[@]} -gt 0 ]]; then
  bwrap --dev-bind / / "${mask[@]}" --die-with-parent -- "$probe" --pretty "$@"
else
  "$probe" --pretty "$@"
fi
