#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Generator CLI edge cases, Nix-level checks (pathFor validation), and
# optionally cross-generation checks.
#
# Usage: tests/cli-and-nix.sh
#   FLATNIX_CROSS_CHECK=1  also cross-builds the aarch64 and i686 filters and
#                          checks they are byte-identical to what a native
#                          generator on that arch emits (aarch64 via
#                          qemu-user from nixpkgs, i686 runs directly on an
#                          x86_64 kernel). Builds a cross toolchain.
set -uo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
seccomp=$(cd "$here/.." && pwd)
# The nixpkgs of flake.lock (not the flake registry's, which is whatever the
# machine pins or the latest unstable).
np=$(nix eval --raw --inputs-from "$seccomp/.." nixpkgs#path) || exit 1
P="(import $np {})"
fails=0 passes=0
ok() { passes=$((passes + 1)); echo "ok   $*"; }
bad() { fails=$((fails + 1)); echo "FAIL $*"; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

gen=$(nix build --impure --no-link --print-out-paths --expr "$P.callPackage $seccomp/package.nix {}")/bin/flatnix-seccomp-gen || exit 1
filters=$(nix build --impure --no-link --print-out-paths --expr "$P.callPackage $seccomp/filters.nix {}") || exit 1

expect_rc() { # want_rc description cmd...
  local want=$1 desc=$2; shift 2
  "$@" >/dev/null 2>"$tmp/err"; local rc=$?
  if [[ $rc == "$want" ]]; then ok "$desc (rc=$rc)"; else bad "$desc: rc=$rc, want $want: $(cat "$tmp/err")"; fi
}

echo "# CLI"
expect_rc 0 "default BPF to file" "$gen" -o "$tmp/a.bpf"
if cmp -s "$tmp/a.bpf" "$filters/base.bpf"; then ok "default output == base.bpf"; else bad "default output != base.bpf"; fi
expect_rc 2 "unknown --arch x86-64 rejected" "$gen" --arch x86-64 -o "$tmp/x"
expect_rc 2 "--no-native-arch without --arch rejected" "$gen" --arch none --no-native-arch -o "$tmp/x"
expect_rc 2 "extra positional arg rejected" "$gen" foo -o "$tmp/x"
expect_rc 1 "BPF write error (/dev/full)" "$gen" -o /dev/full
expect_rc 1 "PFC write error (/dev/full)" "$gen" --pfc -o /dev/full
expect_rc 1 "missing output dir" "$gen" -o "$tmp/nope/x.bpf"
"$gen" --no-native-arch --arch "$(uname -m | sed 's/^i.86$/i386/')" -o "$tmp/b.bpf" 2>/dev/null
if cmp -s "$tmp/b.bpf" "$filters/base.bpf"; then ok "--no-native-arch is a no-op for the native arch"; else bad "--no-native-arch changed native output"; fi

echo "# --no-io-uring (the stacked filter, flatnix only)"
expect_rc 0 "--no-io-uring to file" "$gen" --no-io-uring -o "$tmp/nu.bpf"
if cmp -s "$tmp/nu.bpf" "$filters/stacked/no-io-uring.bpf"; then ok "--no-io-uring output == stacked/no-io-uring.bpf"; else bad "--no-io-uring output != stacked/no-io-uring.bpf"; fi
if cmp -s "$tmp/nu.bpf" "$filters/base.bpf"; then bad "--no-io-uring equals base.bpf"; else ok "--no-io-uring differs from base.bpf"; fi
"$gen" --no-io-uring --pfc -o "$tmp/nu.pfc"
if grep -q io_uring_setup "$tmp/nu.pfc" && ! grep -qE 'socket|clone3|keyctl' "$tmp/nu.pfc"; then
  ok "--no-io-uring PFC has the io_uring rules and none of Flatpak's"
else bad "--no-io-uring PFC: $(cat "$tmp/nu.pfc")"; fi
for flag in --devel --multiarch --bluetooth --canbus --userns --nsnomount --personality-linux32; do
  expect_rc 2 "--no-io-uring with $flag rejected" "$gen" --no-io-uring "$flag" -o "$tmp/x"
done
nu=$(nix eval --impure --raw --expr "($P.callPackage $seccomp/filters.nix {}).noIoUring")
if [[ $nu == "$filters/stacked/no-io-uring.bpf" ]]; then ok "passthru.noIoUring -> stacked/no-io-uring.bpf"; else bad "noIoUring gave $nu"; fi

echo "# Nix pathFor"
F="($P.callPackage $seccomp/filters.nix {})"
got=$(nix eval --impure --raw --expr "$F.pathFor { devel = true; canbus = true; }")
if [[ $got == "$filters/devel-canbus.bpf" ]]; then ok "pathFor {devel,canbus} -> devel-canbus.bpf"; else bad "pathFor gave $got"; fi
got=$(nix eval --impure --raw --expr "$F.pathFor { devel = true; userns = true; }")
if [[ $got == "$filters/devel-userns.bpf" ]]; then ok "pathFor {devel,userns} -> devel-userns.bpf"; else bad "pathFor gave $got"; fi
"$gen" --userns -o "$tmp/u.bpf"
if cmp -s "$tmp/u.bpf" "$filters/userns.bpf"; then ok "--userns output == userns.bpf"; else bad "--userns output != userns.bpf"; fi
if cmp -s "$tmp/u.bpf" "$filters/base.bpf"; then bad "--userns changes nothing"; else ok "--userns differs from base.bpf"; fi
got=$(nix eval --impure --raw --expr "$F.pathFor { devel = true; nsnomount = true; }")
if [[ $got == "$filters/devel-nsnomount.bpf" ]]; then ok "pathFor {devel,nsnomount} -> devel-nsnomount.bpf"; else bad "pathFor gave $got"; fi
"$gen" --nsnomount -o "$tmp/n.bpf"
if cmp -s "$tmp/n.bpf" "$filters/nsnomount.bpf"; then ok "--nsnomount output == nsnomount.bpf"; else bad "--nsnomount output != nsnomount.bpf"; fi
if cmp -s "$tmp/n.bpf" "$tmp/u.bpf" || cmp -s "$tmp/n.bpf" "$filters/base.bpf"; then bad "--nsnomount equals userns.bpf or base.bpf"; else ok "--nsnomount differs from userns.bpf and base.bpf"; fi
expect_rc 2 "--userns with --nsnomount rejected" "$gen" --userns --nsnomount -o "$tmp/x"
if nix eval --impure --raw --expr "$F.pathFor { userns = true; nsnomount = true; }" >/dev/null 2>"$tmp/err"; then
  bad "pathFor accepted userns and nsnomount together"
elif grep -q "exclude each other" "$tmp/err"; then ok "pathFor rejects userns with nsnomount"
else bad "unexpected error: $(cat "$tmp/err")"; fi
got=$(nix eval --impure --raw --expr "$F.pathFor { }")
if [[ $got == "$filters/base.bpf" ]]; then ok "pathFor {} -> base.bpf"; else bad "pathFor {} gave $got"; fi
if nix eval --impure --raw --expr "$F.pathFor { bluetoth = true; }" >/dev/null 2>"$tmp/err"; then
  bad "pathFor accepted typo 'bluetoth'"
else
  if grep -q "unknown flag(s) bluetoth" "$tmp/err"; then ok "pathFor rejects typo 'bluetoth'"; else bad "unexpected error: $(cat "$tmp/err")"; fi
fi
if nix eval --impure --raw --expr "$F.pathFor { devel = \"yes\"; }" >/dev/null 2>&1; then
  bad "pathFor accepted non-bool"
else ok "pathFor rejects non-bool value"; fi

if [[ ${FLATNIX_CROSS_CHECK:-} == 1 ]]; then
  echo "# cross generation"
  flagsof() { [[ $1 == base ]] || tr '-' '\n' <<<"$1" | sed 's/^/--/' | tr '\n' ' '; }
  qemu=$(nix build --impure --no-link --print-out-paths --expr "$P.qemu-user")/bin/qemu-aarch64
  for spec in "aarch64-multiplatform:$qemu" "gnu32:"; do
    plat=${spec%%:*} runner=${spec#*:}
    xgen=$(nix build --impure --no-link --print-out-paths --expr "$P.pkgsCross.$plat.callPackage $seccomp/package.nix {}")/bin/flatnix-seccomp-gen
    xfilt=$(nix build --impure --no-link --print-out-paths --expr "$P.pkgsCross.$plat.callPackage $seccomp/filters.nix {}") || { bad "cross build $plat"; continue; }
    same=0
    for f in "$xfilt"/*.bpf; do
      n=$(basename "$f" .bpf)
      # shellcheck disable=SC2046
      $runner "$xgen" $(flagsof "$n") -o "$tmp/x.bpf" && cmp -s "$tmp/x.bpf" "$f" && same=$((same + 1))
    done
    if [[ $same == 32 ]]; then ok "$plat: cross-generated == native-generated for 32/32"; else bad "$plat: only $same/32 identical"; fi
  done
fi

echo "# passed: $passes  failed: $fails"
[[ $fails -eq 0 ]]
