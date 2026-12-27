#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Build the fuzz targets and run each for SECONDS (README.md). Needs the
# fuzz shell: `nix develop .#fuzz`, or `just fuzz` from the default shell.
#
#   launcher/fuzz/run.sh SECONDS [TARGET...]    default: every target
#
# One libFuzzer process per target, one at a time, at most 1 GiB each. The
# corpus grows in launcher/fuzz/corpus/<target> (not tracked; the weekly
# workflow caches it), crashes land in launcher/fuzz/artifacts/<target>/
# (the workflow uploads them) and are printed base64-encoded; the exit
# status is non-zero if any target crashed.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
cd "$here"
seconds=${1:?usage: run.sh SECONDS [TARGET...]}
shift
mapfile -t all < <(cargo fuzz list)
targets=("$@")
[ ${#targets[@]} -gt 0 ] || targets=("${all[@]}")

# -s none: the targets are safe Rust; the stable rustc has no sanitizer
# runtimes (RUSTC_BOOTSTRAP=1 is set by the fuzz shell for cargo-fuzz's
# instrumentation flags). --features glib: the differential targets
# against libglib (the fuzz shell has it).
cargo fuzz build -s none --features glib
bin=target/$(rustc -vV | sed -n 's/^host: //p')/release

# Seeds beyond what libFuzzer makes up: the committed seeds/<target> (also
# replayed by tests/replay.rs), and the example profiles.
seeds() {
    [ ! -d "seeds/$1" ] || echo "seeds/$1"
    case $1 in
        profile) echo ../../docs/examples ;;
    esac
}

failed=()
for t in "${targets[@]}"; do
    mkdir -p "corpus/$t" "artifacts/$t"
    echo "== $t (${seconds}s)"
    # shellcheck disable=SC2046
    if ! "$bin/$t" "corpus/$t" $(seeds "$t") -max_total_time="$seconds" -rss_limit_mb=1024 \
        -timeout=10 -print_final_stats=1 -artifact_prefix="artifacts/$t/" >"artifacts/$t.log" 2>&1; then
        failed+=("$t")
        # GLib's own assertion failures print no panic message
        grep -E -A20 'panicked|^GLib.*:ERROR:|ERROR: libFuzzer' "artifacts/$t.log" | head -40 || true
        for f in "artifacts/$t"/*; do
            [ -f "$f" ] || continue
            echo "-- $f (base64):"
            base64 -w0 "$f"
            echo
        done
    fi
    grep -E '^stat::(number_of_executed_units|peak_rss_mb)' "artifacts/$t.log" || true
done

if [ ${#failed[@]} -gt 0 ]; then
    echo "crashed: ${failed[*]}"
    exit 1
fi
echo "no crashes in ${targets[*]}"
