#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Byte-for-byte comparison of flatnix filters with the BPF that the host's
# real `flatpak run` passes to bubblewrap.
#
# Usage: tests/compare-with-flatpak.sh FILTERS_DIR APP_ID
#
# Works by pointing FLATPAK_BWRAP at a fake bwrap that dumps the --seccomp fd
# and exits without running anything. --devel is run with
# --runtime=<app's Platform runtime> so no SDK needs to be installed.
# Note: results also depend on the host flatpak's libseccomp version.
#
# checks.<system>.seccomp-flatpak-parity (tests/flatpak-parity.nix) runs this
# script in the Nix build sandbox, against nixpkgs' flatpak and a synthetic
# app installed in a throwaway user installation.
set -euo pipefail
filters=$1 app=$2
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
python=$(command -v python3) || { echo "compare: python3 not found" >&2; exit 1; }

# the interpreter by absolute path: the Nix build sandbox has no /usr/bin/env
{
  echo "#!$python"
  cat <<'EOF'
import os, sys
out = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "target")).read().strip()
def scan(a):
    i = 0
    while i < len(a):
        if a[i] == "--args":
            scan(os.read(int(a[i + 1]), 1 << 20).decode().split("\0")); i += 2; continue
        if a[i] == "--add-seccomp-fd" or (a[i] == "--seccomp" and os.path.exists(out)):
            # a stacked or second filter would go unchecked: refuse it
            if os.path.exists(out):
                os.unlink(out)
            sys.exit("fakebwrap: " + a[i] + " seen; only one --seccomp is compared")
        if a[i] == "--seccomp":
            d = b""
            while (c := os.read(int(a[i + 1]), 65536)):
                d += c
            open(out, "wb").write(d); i += 2; continue
        i += 1
scan(sys.argv[1:])
EOF
} >"$tmp/fakebwrap"
chmod +x "$tmp/fakebwrap"

runtime=$(flatpak info "$app" | awk '/Runtime:/ {print $2}')
# All 16 combinations. Every flag is passed explicitly as --allow=X or
# --disallow=X so the app's own metadata/overrides (e.g. features=devel)
# cannot change the result. --allow=devel sets FLATPAK_RUN_FLAG_DEVEL exactly
# like `flatpak run --devel` does (flatpak_context_features_to_run_flags);
# --runtime keeps flatpak from switching to the SDK.
rc=0 n_same=0
for mask in $(seq 0 15); do
  name="" opts=""
  i=0
  for f in devel multiarch bluetooth canbus; do
    if (( mask >> i & 1 )); then
      name+="${name:+-}$f"; opts+=" --allow=$f"
    else
      opts+=" --disallow=$f"
    fi
    i=$((i + 1))
  done
  name=${name:-base}
  echo "$tmp/$name.cap" >"$tmp/target"
  rm -f "$tmp/$name.cap"
  # shellcheck disable=SC2086
  FLATPAK_BWRAP=$tmp/fakebwrap flatpak run $opts --runtime="$runtime" --command=true "$app" >/dev/null 2>"$tmp/err" || true
  if [[ ! -s $tmp/$name.cap ]]; then
    echo "compare: [$name] could not capture flatpak's filter; flatpak run said:"
    sed 's/^/  /' "$tmp/err"
    rc=1
  elif cmp -s "$tmp/$name.cap" "$filters/$name.bpf"; then
    echo "compare: [$name] IDENTICAL to flatpak run$opts"; n_same=$((n_same + 1))
  else
    echo "compare: [$name] DIFFERS from flatpak run$opts"; rc=1
  fi
done
echo "compare: $n_same/16 identical"
exit $rc
