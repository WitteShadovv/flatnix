#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Behavioural tests for the flatnix seccomp filters.
#
# Usage: tests/run.sh [FILTERS_DIR]
#   FILTERS_DIR defaults to building ../default.nix with the nixpkgs of
#   flake.lock.
#
# For each of the 48 pre-generated filters (Flatpak's 16, and the same 16
# with each flatnix-only flag, `userns` and `nsnomount`) this runs
# tests/probe.py inside
#   bwrap --ro-bind / / --dev /dev --proc /proc --seccomp 3 3<FILTER
# and compares every probe against the result expected from Flatpak's rules
# (allowed probes must match an unfiltered bwrap baseline run). Then it runs
# the probe again with the flatnix-only stacked/no-io-uring.bpf added
# (hardening.ioUring = "deny"):
#   bwrap ... --add-seccomp-fd 3 --add-seccomp-fd 4 3<FILTER 4<no-io-uring.bpf
# where the io_uring syscalls must return ENOSYS and every other probe must
# give what FILTER alone gives (the socket-family rules included).
#
# Optional (x86_64): FLATNIX_SECCOMP_PROBE32=<static i386 probe, probe32.nix>
# also probes the i386 ABI under every *multiarch*.bpf (`int $0x80`), and
# checks that its verdicts are those of the x86_64 probe for the same filter.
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
# the flatnix-only filter that is stacked on top of one of the 48
stacked=$filters/stacked/no-io-uring.bpf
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
  [mount]=EPERM [umount2]=EPERM [chroot]=EPERM [clone3]=ENOSYS [open_tree]=ENOSYS
  [fsopen]=ENOSYS [mount_setattr]=ENOSYS [ioctl_TIOCSTI]=EPERM
  [ioctl_TIOCLINUX]=EPERM [syslog_dmesg]=EPERM [keyctl]=EPERM
  [add_key]=EPERM [acct]=EPERM [set_mempolicy]=EPERM [uselib]=EPERM)
blocked_families=(sock_AF_PACKET sock_AF_KEY sock_AF_ALG sock_AF_VSOCK sock_AF_XDP)
# What the flatnix-only variants allow (and nothing else): `userns` (cli
# sandboxes' nested bubblewrap) also the mount syscalls, `nsnomount` (GUI
# apps) only namespaces and chroot.
userns_allowed=(clone_CLONE_NEWUSER unshare_NEWUSER mount umount2 chroot)
nsnomount_allowed=(clone_CLONE_NEWUSER unshare_NEWUSER chroot)
# Probes in a new user+mount namespace (probe.py in_new_ns): without either
# flag the namespace cannot be created; then each syscall is let through
# (the unfiltered baseline) or blocked with EPERM.
ns_probes=(ns_mount ns_umount2 ns_pivot_root ns_chroot)
nsnomount_ns_allowed=(ns_chroot)
# What probe32.c probes through the i386 ABI, and the x86_64 results of the
# same probes per filter ("<filter>:<probe>").
probe32_names=(ns_mount ns_umount2 ns_pivot_root unshare_NEWUSER clone3 ioctl_TIOCSTI ioctl_TIOCLINUX)
declare -A x64=()
# Not in Flatpak's filter (unfiltered there); ENOSYS with stacked/no-io-uring.bpf.
io_uring=(io_uring_setup io_uring_enter io_uring_register)
if [[ ! -f $stacked ]]; then
  fails=$((fails + 1)); echo "FAIL stacked/no-io-uring.bpf is missing from $filters"
fi
for p in "${io_uring[@]}"; do
  if [[ ${base[$p]} == ENOSYS ]]; then
    notes=$((notes + 1)); echo "note: $p is already ENOSYS without seccomp (inconclusive)"
  fi
done

# The stacked filter alone changes nothing but the io_uring syscalls.
if [[ -f $stacked ]]; then
  declare -A got=()
  while read -r k v; do got[$k]=$v; done < <("${BWRAP[@]}" --add-seccomp-fd 3 "${PY[@]}" 3<"$stacked")
  fails_before=$fails
  for p in "${!base[@]}"; do
    if [[ " ${io_uring[*]} " == *" $p "* ]]; then
      check no-io-uring "$p" "${got[$p]:-}" ENOSYS
    else
      check no-io-uring "$p" "${got[$p]:-}" "${base[$p]}"
    fi
  done
  if [[ $fails -eq $fails_before ]]; then echo "ok   [no-io-uring alone] ${#got[@]} probes"; else echo "FAIL [no-io-uring alone]"; fi
  unset got
fi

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
    elif has nsnomount && [[ " ${nsnomount_allowed[*]} " == *" $p "* ]]; then
      check "$name" "$p" "${got[$p]}" "${base[$p]}"
    else
      check "$name" "$p" "${got[$p]}" "${always_blocked[$p]}"
    fi
  done
  for p in "${ns_probes[@]}"; do
    # no nested user namespace even without a filter: cannot be probed (noted below)
    [[ ${base[$p]} == unshare_* ]] && continue
    if has userns || { has nsnomount && [[ " ${nsnomount_ns_allowed[*]} " == *" $p "* ]]; }; then
      check "$name" "$p" "${got[$p]}" "${base[$p]}"
    elif has nsnomount; then
      check "$name" "$p" "${got[$p]}" EPERM
    else
      check "$name" "$p" "${got[$p]}" unshare_EPERM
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
  # Flatpak's filters leave io_uring alone
  for p in "${io_uring[@]}"; do check "$name" "$p" "${got[$p]}" "${base[$p]}"; done
  if [[ $fails -eq $fails_before ]]; then echo "ok   [$name] ${#got[@]} probes"; else echo "FAIL [$name]"; fi
  # the x86_64 verdicts the i386 probe must repeat (below)
  for p in "${probe32_names[@]}"; do x64[$name:$p]=${got[$p]}; done

  # Stacked with no-io-uring.bpf (bwrap: both through --add-seccomp-fd,
  # which it refuses to combine with --seccomp): io_uring gets ENOSYS and
  # every other probe what this filter alone gives.
  if [[ -f $stacked ]]; then
    fails_before=$fails
    declare -A got2=()
    while read -r k v; do got2[$k]=$v; done < <("${BWRAP[@]}" --add-seccomp-fd 3 --add-seccomp-fd 4 "${PY[@]}" 3<"$f" 4<"$stacked")
    for p in "${!got[@]}"; do
      if [[ " ${io_uring[*]} " == *" $p "* ]]; then
        check "$name+no-io-uring" "$p" "${got2[$p]:-}" ENOSYS
      else
        check "$name+no-io-uring" "$p" "${got2[$p]:-}" "${got[$p]}"
      fi
    done
    if [[ $fails -eq $fails_before ]]; then echo "ok   [$name+no-io-uring] ${#got2[@]} probes"; else echo "FAIL [$name+no-io-uring]"; fi
    unset got2
  fi
  unset got
done

# The i386 ABI of the multiarch filters: the same verdicts through int 0x80.
if [[ -n ${FLATNIX_SECCOMP_PROBE32:-} ]]; then
  declare -A base32=()
  while read -r k v; do base32[$k]=$v; done < <("${BWRAP[@]}" "$FLATNIX_SECCOMP_PROBE32")
  if [[ ${#base32[@]} -ne $((${#probe32_names[@]} + ${#io_uring[@]})) ]]; then
    fails=$((fails + 1)); echo "FAIL [i386] the probe did not run without a filter (IA-32 emulation?)"
  fi
  for p in ioctl_TIOCSTI ioctl_TIOCLINUX clone3; do
    if [[ ${base32[$p]:-} == "${always_blocked[$p]}" ]]; then
      notes=$((notes + 1)); echo "note: i386 $p is already ${base32[$p]} without seccomp (inconclusive)"
    fi
  done
  for f in "$filters"/*multiarch*.bpf; do
    name=$(basename "$f" .bpf)
    has() { [[ -$name- == *-$1-* ]]; }
    fails_before=$fails
    declare -A got=()
    while read -r k v; do got[$k]=$v; done < <("${BWRAP[@]}" --seccomp 3 "$FLATNIX_SECCOMP_PROBE32" 3<"$f")
    for p in ioctl_TIOCSTI ioctl_TIOCLINUX clone3; do check "i386 $name" "$p" "${got[$p]:-}" "${always_blocked[$p]}"; done
    if has userns || has nsnomount; then
      check "i386 $name" unshare_NEWUSER "${got[unshare_NEWUSER]:-}" "${base32[unshare_NEWUSER]:-}"
    else
      check "i386 $name" unshare_NEWUSER "${got[unshare_NEWUSER]:-}" EPERM
    fi
    for p in ns_mount ns_umount2 ns_pivot_root; do
      [[ ${base32[$p]:-} == unshare_* ]] && continue # noted for the x86_64 probe
      if has userns; then
        check "i386 $name" "$p" "${got[$p]:-}" "${base32[$p]:-}"
      elif has nsnomount; then
        check "i386 $name" "$p" "${got[$p]:-}" EPERM
      else
        check "i386 $name" "$p" "${got[$p]:-}" unshare_EPERM
      fi
    done
    # the same verdict as the x86_64 probe (whose ioctls use a terminal, so
    # only a filter's own errno is comparable)
    for p in "${probe32_names[@]}"; do
      [[ ${base32[$p]:-} == unshare_* || ${base[$p]} == unshare_* ]] && continue
      [[ $p == ioctl_* && ${x64[$name:$p]} != EPERM ]] && continue
      check "i386 $name (= x86_64)" "$p" "${got[$p]:-}" "${x64[$name:$p]}"
    done
    # Flatpak's filters leave io_uring alone; the stacked filter covers the
    # i386 ABI that a multiarch filter allows
    for p in "${io_uring[@]}"; do check "i386 $name" "$p" "${got[$p]:-}" "${base32[$p]:-}"; done
    if [[ -f $stacked ]]; then
      declare -A got2=()
      while read -r k v; do got2[$k]=$v; done < <("${BWRAP[@]}" --add-seccomp-fd 3 --add-seccomp-fd 4 "$FLATNIX_SECCOMP_PROBE32" 3<"$f" 4<"$stacked")
      for p in "${io_uring[@]}"; do check "i386 $name+no-io-uring" "$p" "${got2[$p]:-}" ENOSYS; done
      for p in "${probe32_names[@]}"; do check "i386 $name+no-io-uring" "$p" "${got2[$p]:-}" "${got[$p]:-}"; done
      unset got2
    fi
    if [[ $fails -eq $fails_before ]]; then echo "ok   [i386 $name] ${#got[@]} probes"; else echo "FAIL [i386 $name]"; fi
    unset got
  done
fi

# Inconclusive probes: the unfiltered baseline already returns the errno the
# filter would, so a pass there does not prove the filter acts.
for p in "${ns_probes[@]}"; do
  if [[ ${base[$p]} == unshare_* ]]; then
    notes=$((notes + 1)); echo "note: $p: no nested user namespace without seccomp on this host (${base[$p]}; not probed)"
  fi
done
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
# nsnomount: namespaces and chroot as a browser's sandbox uses them, but no
# mount (tmpfs, overlayfs, ...) in them; userns (nested bwrap) can mount
if "${BWRAP[@]}" --seccomp 3 unshare -Ur chroot / true 3<"$filters/nsnomount.bpf"; then
  passes=$((passes + 1)); echo "  unshare -Ur chroot / under nsnomount.bpf: works"
else fails=$((fails + 1)); echo "FAIL unshare -Ur chroot / under nsnomount.bpf"; fi
if "${BWRAP[@]}" --seccomp 3 unshare -Urm mount -t tmpfs none /tmp 3<"$filters/devel-nsnomount.bpf" 2>/dev/null; then
  fails=$((fails + 1)); echo "FAIL unshare -Urm mount -t tmpfs succeeded under devel-nsnomount.bpf"
else passes=$((passes + 1)); echo "  unshare -Urm mount -t tmpfs under devel-nsnomount.bpf: refused"; fi
if "${BWRAP[@]}" --seccomp 3 unshare -Urm mount -t tmpfs none /tmp 3<"$filters/userns.bpf"; then
  passes=$((passes + 1)); echo "  unshare -Urm mount -t tmpfs under userns.bpf: works"
else fails=$((fails + 1)); echo "FAIL unshare -Urm mount -t tmpfs under userns.bpf"; fi
if out=$("${BWRAP[@]}" --seccomp 3 sh -c 'ls / >/dev/null && echo hello' 3<"$filters/base.bpf") && [[ $out == hello ]]; then
  passes=$((passes + 1)); echo "  sh/ls: works ($out)"
else fails=$((fails + 1)); echo "FAIL normal program under filter"; fi
if out=$("${BWRAP[@]}" --add-seccomp-fd 3 --add-seccomp-fd 4 sh -c 'ls / >/dev/null && echo hello' 3<"$filters/base.bpf" 4<"$stacked") && [[ $out == hello ]]; then
  passes=$((passes + 1)); echo "  sh/ls under base.bpf + no-io-uring.bpf: works ($out)"
else fails=$((fails + 1)); echo "FAIL normal program under base.bpf + no-io-uring.bpf"; fi

if [[ -n ${FLATNIX_COMPARE_APP:-} ]]; then
  if "$here/compare-with-flatpak.sh" "$filters" "$FLATNIX_COMPARE_APP"; then passes=$((passes + 1)); else fails=$((fails + 1)); fi
fi

echo "# passed: $passes  failed: $fails  inconclusive-notes: $notes"
[[ $fails -eq 0 ]]
