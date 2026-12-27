# flatnix seccomp filters

This directory ports Flatpak's sandbox seccomp filter (`setup_seccomp()` in
`common/flatpak-run.c`) to a small libseccomp program, and pre-generates
the BPF filters that the launcher passes to `bwrap --seccomp FD`.

The port is pinned to upstream commit
`flatpak/flatpak@7f83d9ed987b3bc00aeff005cca4ff7df09f635a` (2026-12-03).
`src/flatpak-syscalls-private.h` is copied verbatim from that commit.
Licence: see [Licence and attribution](#licence-and-attribution).

The generated BPF is byte-identical to what `flatpak run` gives `bwrap`
for all 16 combinations of `--allow` and `--disallow` of `devel`,
`multiarch`, `bluetooth` and `canbus`, when both use the same libseccomp.
CI checks this on every run against the flatpak in nixpkgs, on x86_64 and
aarch64: see [Comparison with Flatpak](#comparison-with-flatpak).

## Layout

| File | Purpose |
|---|---|
| `src/flatnix-seccomp-gen.c` | the port, as a command-line generator |
| `src/flatpak-syscalls-private.h` | upstream's fallback `__NR_*` numbers, verbatim |
| `package.nix` | `flatnix-seccomp-gen` (stdenv and libseccomp) |
| `filters.nix` | a derivation with all 16 flag combinations as `.bpf` files (and `pfc/*.pfc` dumps), plus the same 16 with the flatnix-only `userns` flag and the same 16 with the flatnix-only `nsnomount` flag, plus the stacked `stacked/no-io-uring.bpf` |
| `default.nix` | standalone entry point: `{ filters, generator }` (the attribute set is `filters`) |
| `tests/run.sh` | behavioural tests under `bwrap` for all 48 filters, alone and with `stacked/no-io-uring.bpf` |
| `tests/probe.py` | syscall probes used by `run.sh` |
| `tests/compare-with-flatpak.sh` | byte-for-byte comparison with real `flatpak run` (all 16 combinations) |
| `tests/flatpak-parity.nix` | `checks.<system>.seccomp-flatpak-parity` (x86_64 and aarch64): runs `compare-with-flatpak.sh` against nixpkgs' flatpak in the build sandbox |
| `tests/golden.nix`, `tests/golden-x86_64.json` | `checks.x86_64-linux.seccomp-golden`: the sha256 of the 16 Flatpak filters per libseccomp version, so a byte that changes fails CI |
| `tests/probe32.c`, `tests/probe32.nix` | a static i386 probe (`int $0x80`) that `run.sh` runs under every `*multiarch*.bpf` in `seccomp-behaviour` |
| `tests/cli-and-nix.sh` | generator CLI edge cases, `pathFor` validation, an optional cross-generation check |

## Generator CLI

```text
flatnix-seccomp-gen [--devel] [--multiarch] [--bluetooth] [--canbus]
                    [--userns | --nsnomount]
                    [--arch x86_64|i386|aarch64|arm|none] [--personality-linux32]
                    [--no-native-arch] [-o FILE] [--pfc] [-v]
flatnix-seccomp-gen --no-io-uring [--arch ...] [--no-native-arch] [-o FILE] [--pfc] [-v]
```

`--arch` defaults to the arch the generator was compiled for. Flatpak passes
the app's arch here. The generator rejects any value other than the four
arches Flatpak handles and `none`, with exit code 2. Upstream falls back to
a native-only filter without a message, so a typo such as `x86-64` would
drop the multiarch handling unnoticed.

`--no-native-arch` is not in upstream. It removes the arch of the machine
running the generator after `--arch` has been added. `filters.nix` uses it
when cross-compiling, so that filters generated on the build machine are
byte-identical to what the target machine would generate itself.
`tests/cli-and-nix.sh` checks this with `FLATNIX_CROSS_CHECK=1`.

`--pfc` output is written through a memfd and copied out with checked
writes, because libseccomp's own PFC writer ignores write errors.

`--no-io-uring` is not in upstream. It writes a different filter, not a
variant of Flatpak's: see [The stacked io_uring filter](#the-stacked-io_uring-filter).
It refuses the filter flags (`--devel`, `--multiarch`, `--bluetooth`,
`--canbus`, `--userns`, `--nsnomount`, `--personality-linux32`) with
exit code 2.

`--personality-linux32` corresponds to Flatpak's
`FLATPAK_RUN_FLAG_SET_PERSONALITY` with a 32-bit arch (allowed personality
`PER_LINUX32`). Without it, only `PER_LINUX` (0) is allowed. Flatpak also
calls `personality(PER_LINUX)` before it executes `bwrap`, in case the
launching process has an unusual personality (for example from
`setarch -R`). `flatnix-run` does the same.

## The filters (48 files)

A file is named `base.bpf`, or the enabled flags joined with `-` in the
fixed order `devel`, `multiarch`, `bluetooth`, `canbus`, then `userns` or
`nsnomount` (never both). Examples: `devel.bpf`, `multiarch-bluetooth.bpf`,
`devel-multiarch-bluetooth-canbus.bpf`, `userns.bpf`, `devel-userns.bpf`,
`nsnomount.bpf`, `devel-nsnomount.bpf`.

The 16 Flatpak variants are unchanged from the port compared above. The
other two flags are flatnix additions:

| Flag | Rules left out | Used by |
|---|---|---|
| `userns` | `unshare`, `mount`, `umount`, `umount2`, `pivot_root`, `chroot`, `clone(CLONE_NEWUSER)` | CLI sandboxes with `allowUserNamespaces` (docs/cli-sandbox.md 5.10), so that a tool can start its own nested bubblewrap |
| `nsnomount` | `unshare`, `chroot`, `clone(CLONE_NEWUSER)` | apps with `apps.<name>.allowUserNamespaces` ([Firefox-based browsers](../docs/apps.md#firefox-based-browsers)) |

Both keep every other rule: `setns`, `clone3`, the new mount API,
`TIOCSTI`, `TIOCLINUX` and the socket families. Both also add rules that
Flatpak's filters do not have, which refuse the packet filter
configuration interfaces and io_uring:

| Call | Errno |
|---|---|
| `socket(AF_NETLINK, *, NETLINK_NETFILTER)` (nf_tables and the other nfnetlink subsystems) | `EAFNOSUPPORT` |
| `setsockopt` at `SOL_IP` with `IPT_SO_SET_REPLACE`, `IPT_SO_SET_ADD_COUNTERS`, `ARPT_SO_SET_REPLACE`, `ARPT_SO_SET_ADD_COUNTERS`, `EBT_SO_SET_ENTRIES`, `EBT_SO_SET_COUNTERS` (64, 65, 96, 97, 128, 129) | `EPERM` |
| `setsockopt` at `SOL_IPV6` with `IP6T_SO_SET_REPLACE`, `IP6T_SO_SET_ADD_COUNTERS` (64, 65) | `EPERM` |
| `io_uring_setup`, `io_uring_enter`, `io_uring_register` | `ENOSYS` |

Every operation behind these interfaces needs `CAP_NET_ADMIN`. A sandboxed
process holds it only in a network namespace of its own, which only these
two variants let it create. Nested bubblewrap (`--unshare-net`) and the
browsers' sandboxes set up their network namespace through `NETLINK_ROUTE`,
which stays allowed, as do all other netlink protocols and socket options:
the IPVS options, the read-only x_tables options, xfrm and traffic control
are not refused.
The arguments are compared on their low 32 bits (`SCMP_CMP_MASKED_EQ`, as
for `TIOCSTI`), because the kernel ignores the upper half of an `int`
argument. The socket and `setsockopt` rules are added with
`seccomp_rule_add_exact` and the result is ignored, like the socket family
rules: with a 32-bit arch in the filter (`multiarch`: i386 on x86_64, arm
on aarch64) libseccomp cannot express them for `socketcall()`, and the
multiarch `userns` and `nsnomount` files do not have them (see
[Limits](#limits-and-upstream-behaviour-kept-as-is)). `-v` reports that.

seccomp does not see the requests submitted through an io_uring ring:
`IORING_OP_SOCKET` opens a socket and `IORING_OP_URING_CMD` sets socket
options without a `socket` or `setsockopt` system call. The two variants
therefore refuse io_uring itself, with `ENOSYS` as for `clone3`, so that
libraries fall back to ordinary system calls. These are plain system calls
on every arch, so the multiarch `userns` and `nsnomount` files have them
too. A failure to add them is an error.

With `nsnomount`, a
process can create namespaces and `chroot`, but `mount`, `umount`,
`umount2` and `pivot_root` stay blocked. That is what a browser's own
sandbox needs: Gecko's content processes call
`clone(CLONE_NEWUSER|CLONE_NEWNET|CLONE_NEWIPC)`, probe with `unshare`,
`chroot` into an empty directory, and mount nothing. `clone3` returns
`ENOSYS`, and Gecko falls back to `clone`. The generator refuses `--userns`
together with `--nsnomount`, and so does `pathFor`.

### The stacked io_uring filter

`stacked/no-io-uring.bpf` is not one of the 48 and not a sandbox filter
on its own. With `security.flatnix.hardening.ioUring = "deny"`
([security-tradeoffs.md 1.5](../docs/security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring)),
the launcher loads it on top of one of the 48:

| Rule | Action |
|---|---|
| default | ALLOW |
| `io_uring_setup`, `io_uring_enter`, `io_uring_register` | ENOSYS |
| a syscall of an arch the filter does not list | ALLOW (the filter below decides) |

seccomp cannot inspect the operations a program submits through an
io_uring ring, so argument rules do not apply to them. `ENOSYS` makes the
sandbox look like a kernel built without io_uring, which libraries handle
best (they fall back to other I/O).

The filter covers rings that a sandboxed program sets up itself. A ring
set up outside the sandbox and passed in as a file descriptor is out of
scope: only an unsandboxed process, or a sandbox with io_uring allowed,
can hand one over.

The `userns` and `nsnomount` variants already refuse io_uring with the same
`ENOSYS` (above), so stacking changes nothing for them. Their sandboxes
still get the stacked filter, as every other sandbox does.

The filter always lists the multiarch compat arch (i386 on x86_64, arm on
aarch64), so it also covers the 32-bit ABI that a `multiarch` filter
below it allows. Without `multiarch`, the filter below kills 32-bit
syscalls anyway.

bwrap refuses `--seccomp` together with `--add-seccomp-fd`. With the
stacked filter, the launcher therefore passes both filters through
`--add-seccomp-fd`, Flatpak's first. The kernel runs every loaded filter
and applies the strictest result, so Flatpak's rules act exactly as with
`--seccomp`. `filters.noIoUring` is the store path of the file.

From Nix, `filters.pathFor { devel = true; bluetooth = true; }` gives
`"/nix/store/...-flatnix-seccomp-filters/devel-bluetooth.bpf"`. Unknown
keys (such as the typo `bluetoth`) and non-boolean values are an evaluation
error, so a mistake cannot fall back to `base.bpf`. `filters.names` lists
all 48 names, and `filters.flatpakArch` gives the `--arch` value the
filters were generated for.

### Cross-compilation

The generator that runs at build time comes from `buildPackages`, and
`--arch` is set explicitly from `stdenv.hostPlatform`:

| Host platform | `--arch` |
|---|---|
| x86_64 | `x86_64` |
| i686 | `i386` |
| aarch64 | `aarch64` |
| 32-bit ARM | `arm` |

When the build and host platforms differ, `--no-native-arch` is added as
well. Cross builds to any other arch fail at evaluation time. Native builds
on other arches use `--arch none`, which matches upstream.

### Using a filter with bwrap

```sh
exec bwrap ... --seccomp 3 ... -- app "$@" 3< /nix/store/...-flatnix-seccomp-filters/base.bpf
```

## How flatnix uses the filters

`flake.nix` builds the generator and the filters:

```nix
# flake.nix
seccomp-gen = pkgs.callPackage ./seccomp/package.nix { };
seccomp-filters = pkgs.callPackage ./seccomp/filters.nix { flatnix-seccomp-gen = seccomp-gen; };
```

The wrapper builder writes the filter directory into each profile as
`seccomp.filtersDir` (`lib/wrapPackage.nix`). At launch, `flatnix-run` opens
`<filtersDir>/<name>.bpf`, where the name comes from the app's effective
features (`seccomp_filter_name_userns` in `launcher/src/context/mod.rs`),
and passes it to `bwrap --seccomp`. With the profile's
`options.ioUring = "deny"` it also opens
`<filtersDir>/stacked/no-io-uring.bpf` and passes both through
`--add-seccomp-fd` (`SeccompFilters` in `launcher/src/run/mod.rs`). Spawn
sub-sandboxes do the same with their caller's profile.

All four Flatpak flags come from the app's context features: metadata
`[Context] features=`, merged with overrides and `--allow=` or
`--disallow=`. Upstream also sets `FLATPAK_RUN_FLAG_DEVEL` from
`features=devel` (`flatpak_context_features_to_run_flags`).
`flatpak run --devel` is an extra way for the user to set it.

The directory also builds on its own:
`nix-build seccomp` (with `-I nixpkgs=flake:nixpkgs`) or
`nix build --impure --expr '(import ./seccomp { pkgs = import (builtins.getFlake "nixpkgs") {}; }).filters'`.

## Mapping from Flatpak to flatnix

| Flatpak `setup_seccomp()` element | flatnix | Action or errno |
|---|---|---|
| `seccomp_init(SCMP_ACT_ALLOW)` | same | default allow |
| arch `i386`, `x86_64`, `arm` or `aarch64`, then `seccomp_arch_add` (EEXIST ok) | `--arch` (`filters.nix` takes it from `stdenv.hostPlatform`, the CLI default is the arch the generator was compiled for) | same |
| multiarch extra arches: x86_64 adds `SCMP_ARCH_X86`, aarch64 adds `SCMP_ARCH_ARM` | `--multiarch` | same |
| `syslog`, `uselib`, `acct`, `quotactl` | always | EPERM |
| `add_key`, `keyctl`, `request_key` | always | EPERM |
| `move_pages`, `mbind`, `get_mempolicy`, `set_mempolicy`, `migrate_pages` | always | EPERM |
| `unshare`, `setns`, `mount`, `umount`, `umount2`, `pivot_root`, `chroot` | always | EPERM |
| `clone` with `arg0 & CLONE_NEWUSER` (`arg1` on s390 and CRIS) | always | EPERM |
| `ioctl` with `(arg1 & 0xFFFFFFFF) == TIOCSTI` (CVE-2017-5226) | always | EPERM |
| `ioctl` with `(arg1 & 0xFFFFFFFF) == TIOCLINUX` (CVE-2023-28100) | always | EPERM |
| `clone3` (CVE-2021-41133) | always | ENOSYS |
| `open_tree`, `move_mount`, `fsopen`, `fsconfig`, `fsmount`, `fspick`, `mount_setattr` | always | ENOSYS |
| `modify_ldt` | unless `--multiarch` | EPERM |
| `perf_event_open` | unless `--devel` | EPERM |
| `personality` with `arg0 != allowed_personality` | unless `--devel` | EPERM |
| `ptrace` | unless `--devel` | EPERM |
| `socket` allowlist: AF_UNSPEC, AF_LOCAL, AF_INET, AF_INET6, AF_NETLINK | always allowed | n/a |
| `socket(AF_CAN)` (29) | allowed only with `--canbus` (`FLATPAK_RUN_FLAG_CANBUS`) | else EAFNOSUPPORT |
| `socket(AF_BLUETOOTH)` (31) | allowed only with `--bluetooth` (`FLATPAK_RUN_FLAG_BLUETOOTH`) | else EAFNOSUPPORT |
| `socket` with any other family (each gap `==`, then `>= last+1`), via `seccomp_rule_add_exact`, return value ignored | same | EAFNOSUPPORT |
| EFAULT from `seccomp_rule_add` (syscall unknown on a non-native arch) is ignored with `g_debug` | ignored (`-v` prints it) | n/a |
| `seccomp_export_bpf` to an anonymous temporary file, then `--seccomp fd` | `-o FILE` or stdout, or a prebuilt store file | n/a |
| (no equivalent) | `--pfc` for a human-readable dump | n/a |
| (no equivalent) | `--no-native-arch` (cross generation: drop the generating machine's arch) | n/a |
| (no equivalent) | `--userns`, `--nsnomount`: `socket(AF_NETLINK, *, NETLINK_NETFILTER)` and the x_tables replace and add-counters `setsockopt` options, via `seccomp_rule_add_exact`, return value ignored | EAFNOSUPPORT, EPERM |
| (no equivalent) | `--userns`, `--nsnomount`: `io_uring_setup`, `io_uring_enter`, `io_uring_register`, via `seccomp_rule_add`, any failure is an error | ENOSYS |

Each generator flag matches a Flatpak run flag, and each also comes from
the context feature of the same name (metadata `features=`, overrides, or
`--allow=`):

| Generator flag | Flatpak run flag | Set by |
|---|---|---|
| `--devel` | `FLATPAK_RUN_FLAG_DEVEL` | `features=devel`, `--allow=devel`, or `flatpak run --devel` |
| `--multiarch` | `FLATPAK_RUN_FLAG_MULTIARCH` | `features=multiarch`, `--allow=multiarch` |
| `--bluetooth` | `FLATPAK_RUN_FLAG_BLUETOOTH` | `features=bluetooth`, `--allow=bluetooth` |
| `--canbus` | `FLATPAK_RUN_FLAG_CANBUS` | `features=canbus`, `--allow=canbus` |

## Limits and upstream behaviour kept as is

- Multiarch disables socket-family filtering entirely. Once `SCMP_ARCH_X86`
  is in the filter, `seccomp_rule_add_exact(socket, ...)` fails for every
  family, because i386 uses `socketcall()`. Flatpak ignores that failure, so
  every `multiarch*.bpf` allows all socket families, and `bluetooth` and
  `canbus` make no difference there: the `multiarch` files with and without
  those flags are byte-identical. Real Flatpak behaves the same way, as the
  comparison test confirms. On aarch64 the 32-bit `arm` arch has the same
  effect. The flatnix-only `NETLINK_NETFILTER` and x_tables rules of
  `userns` and `nsnomount` are left out in the same way, so the multiarch
  `userns` and `nsnomount` files allow netfilter configuration in a network
  namespace of the app's own. Their io_uring rules stay.
- The output depends on the libseccomp version, as Flatpak's does. Byte
  equality holds for a flatpak and a generator built with the same
  libseccomp, which is what `seccomp-flatpak-parity` compares. A
  distribution's Flatpak linked against another libseccomp version can
  produce other bytes for the same rules.
- Only the host platform's arch is pre-generated. An i386-only app on x86_64
  needs `flatnix-seccomp-gen --arch i386`, and probably
  `--personality-linux32`. `filters.nix` does not build that variant.
- As upstream, a non-multiarch x86_64 filter kills processes that make
  i386 syscalls (libseccomp's bad-arch action). nixpkgs apps that ship i686
  parts (Steam, Wine and similar) need `multiarch` even if their Flathub
  metadata does not declare it. The report flags a package that ships
  dynamically linked 32-bit programs (with a loader in the store) without
  a multiarch grant
  (`CHECK: <path> is a 32-bit program`, `docs/security-tradeoffs.md`
  1.3). It never adds the grant itself, and it does not see 32-bit code
  downloaded at run time.
- The multiarch filter also allows `modify_ldt`, which the other filters
  answer with `EPERM`, as upstream. `tests/run.sh` checks both cases.
- Outside `setup_seccomp()`, and so not part of the port: Flatpak's
  `personality(PER_LINUX)` call before `bwrap`, and `bwrap`'s own options
  such as `--unshare-user`, `--disable-userns` and `--die-with-parent`.
  `flatnix-run` handles those.
- `tests/run.sh` has syscall numbers for x86_64 and aarch64 only. On a host
  where `syslog`, `acct`, `socket(AF_CAN)` or `socket(AF_KEY)` already fail
  without seccomp, those probes are reported as inconclusive.

## Comparison with Flatpak

`checks.<system>.seccomp-flatpak-parity` (`tests/flatpak-parity.nix`)
compares the 16 Flatpak filters that flatnix builds with the BPF that
Flatpak itself produces. It is defined for x86_64 and aarch64 and runs in
CI on both arches, against both nixpkgs branches that CI tests, as part of
the jobs that build every check. It needs no network, no VM and no real
`bwrap`, and takes well under a minute.

What it compares:

- Flatpak's side is the `flatpak` package of the same nixpkgs, built from
  Flatpak's release tarball, not from the port. Evaluation fails unless
  that flatpak and `flatnix-seccomp-gen` are built against the same
  libseccomp derivation.
- flatnix's side is the filters directory that the wrappers use
  (`seccomp-filters`), generated for the build machine's arch.
- All 16 combinations of `devel`, `multiarch`, `bluetooth` and `canbus`.
  Each run passes every flag as `--allow=X` or `--disallow=X`, so nothing
  in the app's metadata changes the result. The files must be equal byte
  for byte.
- Not compared are the flatnix-only `userns` and `nsnomount` variants and
  the stacked io_uring filter, because Flatpak has no equivalent. The i386
  and 32-bit ARM filters are not compared either, because `filters.nix` does
  not pre-generate them. The check covers only the arch it runs on.

How: the build creates a throwaway user installation with a synthetic
runtime and app (no files and no `ldconfig`, so Flatpak skips its library
cache), installs them from a local OSTree repository, and runs
`tests/compare-with-flatpak.sh`. That script runs `flatpak run` once per
combination with `FLATPAK_BWRAP` pointing at a fake `bwrap` that saves the
file passed to `--seccomp` and exits. A second `--seccomp` or an
`--add-seccomp-fd` makes the fake `bwrap` refuse, so a filter Flatpak
stacks on top cannot pass unchecked.

When it fails, the log names every filter that differs and the flatpak and
libseccomp versions. A flatpak update that changes `setup_seccomp()` needs
the change ported to `src/flatnix-seccomp-gen.c` and the pinned commit above
updated. A libseccomp update changes both sides alike and normally passes
here. `seccomp-golden` then fails with the new hashes, which this check has
already confirmed match Flatpak's.

## Testing

```sh
seccomp/tests/run.sh                 # builds the filters with nix, tests all 48 (alone and stacked)
FLATNIX_COMPARE_APP=<installed Flatpak app ID> seccomp/tests/run.sh   # plus the byte comparison with the host's Flatpak (16/16)
nix build .#checks.x86_64-linux.seccomp-flatpak-parity                  # the byte comparison with nixpkgs' flatpak, as in CI
seccomp/tests/cli-and-nix.sh         # CLI edge cases and pathFor validation
FLATNIX_CROSS_CHECK=1 seccomp/tests/cli-and-nix.sh  # plus aarch64 and i686 cross == native (uses qemu-user)
```

## Licence and attribution

The upstream Flatpak code is LGPL-2.1-or-later. flatnix as a whole is
GPL-3.0-or-later (`../LICENSE`). Section 3 of the LGPL-2.1 lets a recipient
apply the terms of the GNU GPL version 2, or any later version, to a copy
of LGPL-2.1 code instead of the LGPL. flatnix uses that option for the code
it derived from Flatpak and distributes that code under GPL-3.0-or-later.
Flatpak's copyright notices are kept.

| File | Upstream source | Copyright (upstream) | Licence in flatnix |
|---|---|---|---|
| `src/flatnix-seccomp-gen.c` | `setup_seccomp()` in `common/flatpak-run.c` | Red Hat, Inc. and Flatpak contributors | GPL-3.0-or-later (derived work, LGPL-2.1 section 3) |
| `src/flatpak-syscalls-private.h` | `common/flatpak-syscalls-private.h`, verbatim | Collabora Ltd. | LGPL-2.1-or-later, unchanged |
| everything else in `seccomp/` | none (flatnix code) | flatnix contributors | GPL-3.0-or-later |

`src/flatpak-syscalls-private.h` is a verbatim copy, so it keeps Flatpak's
LGPL-2.1-or-later notice. LGPL-2.1-or-later code can be combined into a
GPL-3.0-or-later program, so the built `flatnix-seccomp-gen` is distributed
under GPL-3.0-or-later. `COPYING.LGPL-2.1` is the licence text that this
header, and the upstream code the port derives from, are under. The LGPL
requires that its text accompany the code, so the file stays here.
