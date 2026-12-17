# flatnix/seccomp

This is a port of Flatpak's sandbox seccomp filter (`setup_seccomp()` in
`common/flatpak-run.c`) to a small libseccomp program, plus pre-generated BPF
blobs for `bwrap --seccomp FD`.

Upstream commit pinned: **flatpak/flatpak@7f83d9ed987b3bc00aeff005cca4ff7df09f635a**
(2026-12-03). `src/flatpak-syscalls-private.h` is copied verbatim from that commit.
Licence: see [Licence and attribution](#licence-and-attribution).

The generated BPF is byte-identical to what the host's `flatpak run` (1.18.6)
gives bwrap for all 16 combinations of `--allow`/`--disallow` of
`devel`, `multiarch`, `bluetooth` and `canbus` (x86_64, libseccomp 2.6.1).
`tests/compare-with-flatpak.sh` checks this.

## Layout

| file | purpose |
|---|---|
| `src/flatnix-seccomp-gen.c` | the port (CLI generator) |
| `src/flatpak-syscalls-private.h` | verbatim upstream fallback `__NR_*` numbers |
| `package.nix` | `flatnix-seccomp-gen` (stdenv + libseccomp) |
| `filters.nix` | derivation with all 16 flag combinations as `.bpf` (+ `pfc/*.pfc` dumps), plus the same 16 with the flatnix-only `userns` flag and the same 16 with the flatnix-only `nsnomount` flag |
| `default.nix` | standalone entry point: `{ filters, generator }` (the attrset *is* `filters`) |
| `tests/run.sh` | behavioural tests under bwrap for all 48 filters |
| `tests/probe.py` | syscall probes used by `run.sh` |
| `tests/compare-with-flatpak.sh` | byte-for-byte comparison with real `flatpak run` (all 16 combinations) |
| `tests/cli-and-nix.sh` | generator CLI edge cases, `pathFor` validation, optional cross-generation check |

## Generator CLI

```
flatnix-seccomp-gen [--devel] [--multiarch] [--bluetooth] [--canbus]
                    [--arch x86_64|i386|aarch64|arm|none] [--personality-linux32]
                    [--no-native-arch] [-o FILE] [--pfc] [-v]
```

`--arch` defaults to the arch the generator was compiled for. Flatpak passes
the app's arch here. Unlike upstream, values other than the four arches
Flatpak handles (or `none`) are rejected with exit code 2. Upstream silently
falls back to a native-only filter, so a typo such as `x86-64` would quietly
drop the multiarch handling.

`--no-native-arch` is not in upstream. It removes the arch of the machine
running the generator after `--arch` has been added. `filters.nix` uses it
when cross-compiling, so that filters generated on the build machine are
byte-identical to what the target machine would generate itself.
`tests/cli-and-nix.sh` checks this with `FLATNIX_CROSS_CHECK=1`.

`--pfc` output is written through a memfd and copied out with checked
writes. libseccomp's own PFC writer ignores write errors.

`--personality-linux32` corresponds to Flatpak's `FLATPAK_RUN_FLAG_SET_PERSONALITY`
with a 32-bit arch (allowed personality `PER_LINUX32`). Without it, only
`PER_LINUX` (0) is allowed. Flatpak also calls `personality(PER_LINUX)` before it
execs bwrap. Wrappers should do the same if the launching process could have an
unusual personality, for example `setarch -R`.

## Filters derivation (48 files)

Files are named `base.bpf`, or the enabled flags joined with `-` in the fixed
order `devel, multiarch, bluetooth, canbus`, then `userns` or `nsnomount`
(never both). Examples: `devel.bpf`, `multiarch-bluetooth.bpf`,
`devel-multiarch-bluetooth-canbus.bpf`, `userns.bpf`, `devel-userns.bpf`,
`nsnomount.bpf`, `devel-nsnomount.bpf`.

`userns` is **not** a Flatpak flag. `flatnix-seccomp-gen --userns` leaves out
exactly the rules for `unshare`, `mount`, `umount`, `umount2`, `pivot_root`,
`chroot` and `clone(CLONE_NEWUSER)`, so that a tool can start its own nested
bubblewrap. Everything else (`setns`, `clone3`, the new mount API, `TIOCSTI`,
`TIOCLINUX`, the socket families) stays. Only cli sandboxes with
`allowUserNamespaces` (docs/cli-sandbox.md 5.10) use these variants.

`nsnomount` is **not** a Flatpak flag either. `flatnix-seccomp-gen
--nsnomount` leaves out only the rules for `unshare`, `chroot` and
`clone(CLONE_NEWUSER)`: a process can create namespaces and `chroot`, but
`mount`, `umount`, `umount2` and `pivot_root` stay blocked, with everything
`userns` keeps. Apps with `apps.<name>.allowUserNamespaces` use these
variants (README "Firefox-based browsers"). That is what a browser's own
sandbox needs: Gecko's content processes
`clone(CLONE_NEWUSER|CLONE_NEWNET|CLONE_NEWIPC)`, probe with `unshare` and
`chroot` into an empty directory, and mount nothing; `clone3` returns
`ENOSYS` and Gecko falls back to `clone`. The generator refuses `--userns`
together with `--nsnomount`, and so does `pathFor`.

The 16 Flatpak variants are unchanged and stay byte-identical to Flatpak's.

From Nix: `filters.pathFor { devel = true; bluetooth = true; }` gives
`"/nix/store/...-flatnix-seccomp-filters/devel-bluetooth.bpf"`.
Unknown keys (for example the typo `bluetoth`) and non-boolean values cause an
evaluation error, so a mistake cannot silently fall back to `base.bpf`.
`filters.names` lists all 48 names, and `filters.flatpakArch` gives the
`--arch` value the filters were generated for.

Cross-compilation: the generator that runs at build time comes from
`buildPackages`, and `--arch` is set explicitly from
`stdenv.hostPlatform` (x86_64 -> `x86_64`, i686 -> `i386`, aarch64 ->
`aarch64`, 32-bit ARM -> `arm`). When build and host platforms differ,
`--no-native-arch` is added as well. Cross builds to any other arch fail at
evaluation time. Native builds on other arches use `--arch none`, which
matches what upstream does.

Usage in a wrapper:

```sh
exec bwrap ... --seccomp 3 ... -- app "$@" 3< /nix/store/...-flatnix-seccomp-filters/base.bpf
```

## Wiring into the flake (to be done by whoever owns `flake.nix`)

```nix
packages.${system} = rec {
  flatnix-seccomp-gen     = pkgs.callPackage ./seccomp/package.nix { };
  flatnix-seccomp-filters = pkgs.callPackage ./seccomp/filters.nix {
    inherit flatnix-seccomp-gen;   # only used for passthru.generator
  };
};
# In the wrapper generator: `features` is the app's Flatpak context feature
# list, i.e. metadata `[Context] features=...` merged with overrides /
# `--allow=`/`--disallow=`. All four seccomp flags come from that list.
# Upstream sets FLATPAK_RUN_FLAG_DEVEL from `features=devel` too
# (flatpak_context_features_to_run_flags), and `flatpak run --devel` is just an
# extra user-level way to set it.
#   seccompFile = flatnix-seccomp-filters.pathFor {
#     devel     = lib.elem "devel"     features || userDevelOverride;
#     multiarch = lib.elem "multiarch" features;
#     bluetooth = lib.elem "bluetooth" features;
#     canbus    = lib.elem "canbus"    features;
#   };
#   ... bwrap ... --seccomp 3 ... 3< ${seccompFile}
```

`nix-build seccomp` (with `-I nixpkgs=flake:nixpkgs`) or
`nix build --impure --expr '(import ./seccomp { pkgs = import (builtins.getFlake "nixpkgs") {}; }).filters'`
also works on its own.

## Mapping table: Flatpak to flatnix

| Flatpak `setup_seccomp()` element | flatnix | action / errno |
|---|---|---|
| `seccomp_init(SCMP_ACT_ALLOW)` | same | default allow |
| arch `i386`/`x86_64`/`arm`/`aarch64` then `seccomp_arch_add` (EEXIST ok) | `--arch` (`filters.nix`: from `stdenv.hostPlatform`; CLI default: the arch the generator was compiled for) | same |
| multiarch extra arches: x86_64 adds `SCMP_ARCH_X86`, aarch64 adds `SCMP_ARCH_ARM` | `--multiarch` | same |
| `syslog`, `uselib`, `acct`, `quotactl` | always | EPERM |
| `add_key`, `keyctl`, `request_key` | always | EPERM |
| `move_pages`, `mbind`, `get_mempolicy`, `set_mempolicy`, `migrate_pages` | always | EPERM |
| `unshare`, `setns`, `mount`, `umount`, `umount2`, `pivot_root`, `chroot` | always | EPERM |
| `clone` with `arg0 & CLONE_NEWUSER` (`arg1` on s390/CRIS) | always | EPERM |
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
| EFAULT from `seccomp_rule_add` (syscall unknown on non-native arch) is ignored with `g_debug` | ignored (`-v` prints it) | n/a |
| `seccomp_export_bpf` to anonymous tmpfile, then `--seccomp fd` | `-o FILE` / stdout, or prebuilt store file | n/a |
| (no equivalent) | `--pfc` for a human-readable dump | n/a |
| (no equivalent) | `--no-native-arch` (cross generation: drop the generating machine's arch) | n/a |

Flatpak run-flag mapping (every flag also comes from the context feature of
the same name: metadata `features=`, overrides, or `--allow=`):

| generator flag | Flatpak run flag | set by |
|---|---|---|
| `--devel` | `FLATPAK_RUN_FLAG_DEVEL` | `features=devel` / `--allow=devel`, or `flatpak run --devel` |
| `--multiarch` | `FLATPAK_RUN_FLAG_MULTIARCH` | `features=multiarch` / `--allow=multiarch` |
| `--bluetooth` | `FLATPAK_RUN_FLAG_BLUETOOTH` | `features=bluetooth` / `--allow=bluetooth` |
| `--canbus` | `FLATPAK_RUN_FLAG_CANBUS` | `features=canbus` / `--allow=canbus` |

## Known gaps and upstream quirks (kept on purpose)

- **Multiarch disables socket-family filtering entirely.** Once `SCMP_ARCH_X86`
  is in the filter, `seccomp_rule_add_exact(socket, ...)` fails for every
  family, because i386 uses `socketcall()`. Flatpak ignores that failure, so
  every `multiarch*.bpf` allows all socket families, and `bluetooth` and
  `canbus` make no difference there. The `multiarch` files with and without
  those flags are byte-identical. Real Flatpak behaves the same way; the
  comparison test confirms it.
- The output depends on the libseccomp version, as Flatpak's does. Byte
  equality with the host's flatpak was observed with nixpkgs' libseccomp and
  flatpak 1.18.6, but other version pairs could differ.
- Only the host-platform arch is pre-generated. An i386-only app on x86_64
  needs `flatnix-seccomp-gen --arch i386` (and probably
  `--personality-linux32`); `filters.nix` does not build that variant.
- Faithful to upstream, but important for wrappers: a non-multiarch x86_64
  filter kills processes that make i386 syscalls (libseccomp's bad-arch
  action). nixpkgs apps that ship i686 parts (Steam, Wine and similar) need
  `multiarch` even if their Flathub metadata does not declare it. The
  report flags a package that ships dynamically linked 32-bit programs
  without a multiarch grant (`CHECK: 32-bit programs in the package`,
  `docs/security-tradeoffs.md` 1.3); it never adds the grant itself, and
  32-bit code downloaded at run time is not seen.
- Not ported because it is outside `setup_seccomp()`: Flatpak's
  `personality(PER_LINUX)` call before bwrap, and bwrap's own options such as
  `--unshare-user`, `--disable-userns` and `--die-with-parent`. The wrapper
  layer has to handle those.
- `tests/run.sh` only has x86_64 and aarch64 syscall numbers. On this host,
  `syslog`, `acct`, `socket(AF_CAN)` and `socket(AF_KEY)` already fail without
  seccomp, so those probes are reported as inconclusive.

## Testing

```
seccomp/tests/run.sh                 # builds filters via nix, tests all 48
FLATNIX_COMPARE_APP=<installed flatpak app id> seccomp/tests/run.sh   # + byte comparison (16/16)
seccomp/tests/cli-and-nix.sh         # CLI edge cases + pathFor validation
FLATNIX_CROSS_CHECK=1 seccomp/tests/cli-and-nix.sh  # + aarch64/i686 cross == native (uses qemu-user)
```

## Licence and attribution

The upstream Flatpak code is LGPL-2.1-or-later. flatnix as a whole is
GPL-3.0-or-later (`../LICENSE`). Section 3 of the LGPL-2.1 lets a recipient
apply the terms of the GNU GPL version 2, or any later version, to a copy of
LGPL-2.1 code instead of the LGPL. flatnix uses that option for the code it
derived from Flatpak and distributes that code under GPL-3.0-or-later.
Flatpak's copyright notices are kept.

| file | upstream source | copyright (upstream) | licence in flatnix |
|---|---|---|---|
| `src/flatnix-seccomp-gen.c` | `setup_seccomp()` in `common/flatpak-run.c` | Red Hat, Inc. and Flatpak contributors | GPL-3.0-or-later (derived work, LGPL-2.1 section 3) |
| `src/flatpak-syscalls-private.h` | `common/flatpak-syscalls-private.h`, verbatim | Collabora Ltd. | LGPL-2.1-or-later, unchanged |
| everything else in `seccomp/` | none (flatnix code) | flatnix contributors | GPL-3.0-or-later |

`src/flatpak-syscalls-private.h` is a verbatim copy, so it keeps Flatpak's
LGPL-2.1-or-later notice. LGPL-2.1-or-later code can be combined into a
GPL-3.0-or-later program, so the built `flatnix-seccomp-gen` is distributed
under GPL-3.0-or-later. `COPYING.LGPL-2.1` is the licence text that this
header (and the upstream code the port derives from) is under. The LGPL
requires that its text accompany the code, so the file stays here.
