#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
#
# (b) Run the probe under a plain, unconfigured bubblewrap:
#   bwrap --ro-bind / / --dev /dev --proc /proc --unshare-all
# No seccomp, no env clearing, host fs visible read-only. This is the "naive
# bwrap" baseline flatnix must be strictly tighter than. Inside
# controlled-env.sh the real /tmp and /run/user/$UID are swapped for the
# controlled ones (lib.sh desktop_mask_args).
# usage: run-bwrap.sh [probe args...]
set -euo pipefail
. "$(dirname "$0")/lib.sh"
probe=$(probe_bin)
start_host_listener
host_ns=$("$probe" --host-ns)
mask=()
while IFS= read -r -d '' a; do mask+=("$a"); done < <(desktop_mask_args --ro-bind)
bwrap --ro-bind / / --dev /dev --proc /proc "${mask[@]}" --unshare-all --die-with-parent \
  --setenv PROBE_HOST_NS "$host_ns" --setenv PROBE_LABEL "${PROBE_LABEL:-bwrap-plain}" \
  -- "$probe" --pretty "$@"
