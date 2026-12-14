#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Behavioural tests for the flatnix seccomp filters.
#
# Usage: tests/run.sh [FILTERS_DIR]
#   FILTERS_DIR defaults to building ../default.nix with the nixpkgs of
#   flake.lock.
#
# For each of the 32 pre-generated filters (Flatpak's 16, and the same 16
# with the flatnix-only `userns` flag) this runs tests/probe.py inside
#   bwrap --ro-bind / / --dev /dev --proc /proc --seccomp 3 3<FILTER
# and compares every probe against the result expected from Flatpak's rules
# (allowed probes must match an unfiltered bwrap baseline run).
#
# Optional: FLATNIX_COMPARE_APP=<installed flatpak app id> additionally runs
# compare-with-flatpak.sh, checking byte-for-byte equality with the BPF that
# the host's `flatpak run` hands to bwrap.
set -uo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
filters=${1:-}
if [[ -z $filters ]]; then
  echo "# building filters with nix..."
  np=$(nix eval --raw --inputs-from "$here/../.." nixpkgs#path) || exit 1
  filters=$(nix build --impure --no-link --print-out-paths --expr \
    "let pkgs = import $np {}; in (import $here/../default.nix { inherit pkgs; }).filters") || exit 1
fi
echo "# filters: $filters"

BWRAP=(bwrap --ro-bind / / --dev /dev --proc /proc)
PY=(python3 -I "$here/probe.py")
fails=0 passes=0 notes=0

declare -A base
baseline=$("${BWRAP[@]}" "${PY[@]}") || {
  echo "the baseline probe (bwrap without seccomp) failed: are unprivileged user namespaces" >&2
  echo "allowed? (Ubuntu 24.04: sysctl kernel.apparmor_restrict_unprivileged_userns=0)" >&2
  exit 1
}
while read -r k v; do base[$k]=$v; done <<<"$baseline"

check() { # filtername probe got expected
  if [[ $3 == "$4" ]]; then
    passes=$((passes + 1))
  else
    fails=$((fails + 1))
    echo "FAIL [$1] $2: got $3, expected $4"
  fi
}

always_ok=(exec_subprocess thread fork ioctl_TIOCGWINSZ personality_query_linux
           sock_AF_UNIX sock_AF_INET sock_AF_INET6 sock_AF_NETLINK)
declare -A always_blocked=(
  [clone_CLONE_NEWUSER]=EPERM [unshare_NEWUSER]=EPERM [setns]=EPERM
  [mount]=EPERM [chroot]=EPERM [clone3]=ENOSYS [open_tree]=ENOSYS
  [fsopen]=ENOSYS [mount_setattr]=ENOSYS [ioctl_TIOCSTI]=EPERM
  [ioctl_TIOCLINUX]=EPERM [syslog_dmesg]=EPERM [keyctl]=EPERM
  [add_key]=EPERM [acct]=EPERM [set_mempolicy]=EPERM [uselib]=EPERM)
blocked_families=(sock_AF_PACKET sock_AF_KEY sock_AF_ALG sock_AF_VSOCK sock_AF_XDP)
# What the flatnix-only `userns` variants allow (and nothing else).
userns_allowed=(clone_CLONE_NEWUSER unshare_NEWUSER mount chroot)

for f in "$filters"/*.bpf; do
  name=$(basename "$f" .bpf)
  has() { [[ -$name- == *-$1-* ]]; }
  fails_before=$fails
  declare -A got=()
  while read -r k v; do got[$k]=$v; done < <("${BWRAP[@]}" --seccomp 3 "${PY[@]}" 3<"$f")
  if [[ ${#got[@]} -eq 0 ]]; then
    fails=$((fails + 1)); echo "FAIL [$name] probe did not run"; continue
  fi

  for p in "${always_ok[@]}"; do check "$name" "$p" "${got[$p]}" "${base[$p]}"; done
  for p in "${!always_blocked[@]}"; do
    # a syscall this architecture does not have (uselib on aarch64) cannot be probed
    [[ ${base[$p]} == n/a ]] && continue
    if has userns && [[ " ${userns_allowed[*]} " == *" $p "* ]]; then
      check "$name" "$p" "${got[$p]}" "${base[$p]}"
    else
      check "$name" "$p" "${got[$p]}" "${always_blocked[$p]}"
    fi
  done

  # Flatpak quirk (faithfully kept): with multiarch the x86 (socketcall) arch
  # makes seccomp_rule_add_exact() fail, so NO socket family filtering at all.
  sockexp() { if has multiarch || { [[ -n ${2:-} ]] && has "$2"; }; then echo "${base[$1]}"; else echo EAFNOSUPPORT; fi; }
  for p in "${blocked_families[@]}"; do check "$name" "$p" "${got[$p]}" "$(sockexp "$p")"; done
  check "$name" sock_AF_BLUETOOTH "${got[sock_AF_BLUETOOTH]}" "$(sockexp sock_AF_BLUETOOTH bluetooth)"
  check "$name" sock_AF_CAN "${got[sock_AF_CAN]}" "$(sockexp sock_AF_CAN canbus)"

  for p in ptrace_peekuser_self perf_event_open personality_PER_BSD; do
    if has devel; then check "$name" "$p" "${got[$p]}" "${base[$p]}"; else check "$name" "$p" "${got[$p]}" EPERM; fi
  done
  if [[ ${base[modify_ldt_read]} != n/a ]]; then
    if has multiarch; then check "$name" modify_ldt_read "${got[modify_ldt_read]}" "${base[modify_ldt_read]}"
    else check "$name" modify_ldt_read "${got[modify_ldt_read]}" EPERM; fi
  fi
  if [[ $fails -eq $fails_before ]]; then echo "ok   [$name] ${#got[@]} probes"; else echo "FAIL [$name]"; fi
  unset got
done

# Inconclusive probes: the unfiltered baseline already returns the errno the
# filter would, so a pass there does not prove the filter acts.
for p in syslog_dmesg acct sock_AF_CAN sock_AF_KEY; do
  if [[ ${base[$p]} == EPERM || ${base[$p]} == EAFNOSUPPORT ]]; then
    notes=$((notes + 1)); echo "note: $p is already ${base[$p]} without seccomp on this host (inconclusive)"
  fi
done

echo "# CLI demonstrations (base filter):"
"${BWRAP[@]}" --seccomp 3 unshare -U true 3<"$filters/base.bpf" 2>&1 | sed 's/^/  unshare -U: /'
if "${BWRAP[@]}" --seccomp 3 unshare -U true 3<"$filters/base.bpf" 2>/dev/null; then
  fails=$((fails + 1)); echo "FAIL unshare -U succeeded"
else passes=$((passes + 1)); fi
if "${BWRAP[@]}" --seccomp 3 unshare -U true 3<"$filters/userns.bpf"; then
  passes=$((passes + 1)); echo "  unshare -U under userns.bpf: works"
else fails=$((fails + 1)); echo "FAIL unshare -U under userns.bpf"; fi
if out=$("${BWRAP[@]}" --seccomp 3 sh -c 'ls / >/dev/null && echo hello' 3<"$filters/base.bpf") && [[ $out == hello ]]; then
  passes=$((passes + 1)); echo "  sh/ls: works ($out)"
else fails=$((fails + 1)); echo "FAIL normal program under filter"; fi

if [[ -n ${FLATNIX_COMPARE_APP:-} ]]; then
  if "$here/compare-with-flatpak.sh" "$filters" "$FLATNIX_COMPARE_APP"; then passes=$((passes + 1)); else fails=$((fails + 1)); fi
fi

echo "# passed: $passes  failed: $fails  inconclusive-notes: $notes"
[[ $fails -eq 0 ]]
