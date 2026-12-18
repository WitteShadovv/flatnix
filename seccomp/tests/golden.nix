# SPDX-License-Identifier: GPL-3.0-or-later
#
# checks.<system>.seccomp-golden: the 16 Flatpak filters (base.bpf and every
# combination of devel, multiarch, bluetooth, canbus; not the flatnix-only
# userns and nsnomount variants) must keep the sha256 recorded in
# golden-<flatpak arch>.json for the libseccomp version that generated them.
# An entry compared with Flatpak holds filters byte-identical to what
# `flatpak run` hands to bwrap (README.md; tests/compare-with-flatpak.sh);
# `_provenance` in the JSON file says how each entry was taken. A change to
# the generator or the build that changes a single byte fails here, not
# silently in every sandbox.
#
# The BPF depends on the libseccomp version (Flatpak's own does too): a
# libseccomp the file has no entry for fails with the hashes to add, after
# checking them against Flatpak (see `_regenerate` in the JSON file). Only
# defined for arches with a golden file (tests/flake-checks.nix).
{
  lib,
  runCommand,
  jq,
  libseccomp,
  filters,
  golden,
}:
let
  names = lib.filter (
    n: !(lib.hasInfix "userns" n || lib.hasInfix "nsnomount" n)
  ) filters.passthru.names;
in
assert lib.assertMsg (builtins.length names == 16) "seccomp-golden: expected 16 Flatpak filters";
runCommand "flatnix-seccomp-golden"
  {
    nativeBuildInputs = [ jq ];
    inherit golden;
    libseccompVersion = libseccomp.version;
    names = lib.concatStringsSep " " names;
  }
  ''
    got=$(for n in $names; do
      printf '%s %s\n' "$n.bpf" "$(sha256sum < ${filters}/$n.bpf | cut -d' ' -f1)"
    done | jq -R -n '[inputs | split(" ") | {(.[0]): .[1]}] | add')
    want=$(jq --arg v "$libseccompVersion" '.libseccomp[$v] // empty' "$golden")
    if [ -z "$want" ]; then
      echo "seccomp-golden: $golden has no entry for libseccomp $libseccompVersion." >&2
      echo "Check the filters against Flatpak (see _regenerate there), then add:" >&2
      jq -n --arg v "$libseccompVersion" --argjson got "$got" '{($v): $got}' >&2
      exit 1
    fi
    if ! diff <(jq -S . <<< "$want") <(jq -S . <<< "$got") >&2; then
      echo "seccomp-golden: the Flatpak filters changed (< golden, > built; libseccomp $libseccompVersion)" >&2
      exit 1
    fi
    echo "16 filters identical to the golden hashes (libseccomp $libseccompVersion)" > $out
  ''
