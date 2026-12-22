# SPDX-License-Identifier: GPL-3.0-or-later
#
# Pre-generated Flatpak seccomp filters for every combination of
# {devel, multiarch, bluetooth, canbus} (16 files), plus the same 16 with the
# flatnix-only flag `userns` (cli sandboxes with allowUserNamespaces,
# docs/cli-sandbox.md 5.10) and the same 16 with the flatnix-only flag
# `nsnomount` (GUI apps with apps.<name>.allowUserNamespaces: namespaces and
# chroot, no mount syscalls); neither is a Flatpak filter. 48 files, so
# wrappers can do
#
#   bwrap ... --seccomp 3 3< ${filters}/<name>.bpf
#
# with no runtime generation. File naming:
#   base.bpf                        (no flags)
#   <flag>[-<flag>...].bpf          flags in the fixed order
#                                   devel, multiarch, bluetooth, canbus,
#                                   userns | nsnomount (never both)
# e.g. devel-multiarch.bpf, bluetooth-canbus.bpf, devel-multiarch-bluetooth-canbus.bpf,
# userns.bpf, devel-userns.bpf, nsnomount.bpf, devel-nsnomount.bpf
#
# Nix helper: `filters.passthru.pathFor { devel = true; bluetooth = true; }`
# returns the store path string of the matching .bpf.
#
# Not one of the 48: stacked/no-io-uring.bpf (`passthru.noIoUring`), a
# flatnix-only filter that the launcher stacks on top of one of them
# (bwrap --add-seccomp-fd) for hardening.ioUring = "deny":
# io_uring_setup, io_uring_enter and io_uring_register return ENOSYS,
# nothing else changes. It lives in its own directory because it is not a
# whole sandbox filter on its own.
#
# Call with `pkgs.callPackage ./filters.nix { }`. Optional arguments:
#   flatnix-seccomp-gen        host-platform generator, only exposed as
#                              passthru.generator (default: ./package.nix)
#   flatnix-seccomp-gen-build  build-platform generator that is actually run
#                              (default: buildPackages.callPackage ./package.nix)
#
# Cross-compilation: the generator runs on the build platform, and the filter
# is generated for stdenv.hostPlatform via an explicit --arch. When build and
# host differ, --no-native-arch drops the build machine's arch so the result
# matches what the host machine would generate itself.
{
  lib,
  stdenv,
  runCommand,
  callPackage,
  buildPackages,
  flatnix-seccomp-gen ? callPackage ./package.nix { },
  flatnix-seccomp-gen-build ? buildPackages.callPackage ./package.nix { },
}:

let
  host = stdenv.hostPlatform;
  isCross = stdenv.buildPlatform.system != host.system;

  # Flatpak's arch names (flatpak_get_arch()) as understood by setup_seccomp().
  flatpakArch =
    if host.isx86_64 then
      "x86_64"
    else if host.isx86_32 then
      "i386"
    else if host.isAarch64 then
      "aarch64"
    else if host.isAarch32 then
      "arm"
    else
      null;

  archArgs =
    if flatpakArch != null then
      "--arch ${flatpakArch}" + lib.optionalString isCross " --no-native-arch"
    else if !isCross then
      # Upstream also falls back to a native-only filter for other arches.
      "--arch none"
    else
      throw "flatnix-seccomp-filters: cannot cross-generate filters for ${host.system} (upstream Flatpak only handles x86_64/i386/aarch64/arm explicitly); build natively instead";

  flagOrder = [
    "devel"
    "multiarch"
    "bluetooth"
    "canbus"
  ];

  # The flatnix-only flags, always last (never part of a Flatpak filter) and
  # never together: one of them or none.
  flatnixFlags = [
    "userns"
    "nsnomount"
  ];
  allFlags = flagOrder ++ flatnixFlags;

  # All 16 subsets of flagOrder, preserving order, each also with `userns`
  # and with `nsnomount`.
  flatpakSubsets = lib.foldr (f: acc: acc ++ map (s: [ f ] ++ s) acc) [ [ ] ] flagOrder;
  subsets = flatpakSubsets ++ lib.concatMap (x: map (s: s ++ [ x ]) flatpakSubsets) flatnixFlags;

  nameOf = flags: if flags == [ ] then "base" else lib.concatStringsSep "-" flags;

  # Re-sort a subset into canonical order.
  canonical = flags: lib.filter (f: lib.elem f flags) allFlags;

  commands = lib.concatMapStringsSep "\n" (
    s:
    let
      flags = canonical s;
    in
    ''
      flatnix-seccomp-gen ${archArgs} ${
        lib.concatMapStringsSep " " (f: "--${f}") flags
      } -o $out/${nameOf flags}.bpf
      flatnix-seccomp-gen ${archArgs} ${
        lib.concatMapStringsSep " " (f: "--${f}") flags
      } --pfc -o $out/pfc/${nameOf flags}.pfc
    ''
  ) subsets;

  stackedCommands = ''
    flatnix-seccomp-gen ${archArgs} --no-io-uring -o $out/stacked/no-io-uring.bpf
    flatnix-seccomp-gen ${archArgs} --no-io-uring --pfc -o $out/stacked/pfc/no-io-uring.pfc
  '';

  drv =
    runCommand "flatnix-seccomp-filters"
      {
        nativeBuildInputs = [ flatnix-seccomp-gen-build ];
        meta = {
          description = "Pre-generated seccomp BPF filters for bubblewrap, ported from Flatpak";
          homepage = "https://github.com/WitteShadovv/flatnix";
          license = lib.licenses.gpl3Plus;
          platforms = lib.platforms.linux;
        };
        passthru = {
          inherit flagOrder flatnixFlags flatpakArch;
          names = map (s: nameOf (canonical s)) subsets;
          # the stacked filter of hardening.ioUring = "deny" (not one of `names`)
          noIoUring = "${drv}/stacked/no-io-uring.bpf";
          generator = flatnix-seccomp-gen;
          # pathFor { devel ? false, multiarch ? false, bluetooth ? false, canbus ? false,
          #           userns ? false, nsnomount ? false }  (userns and nsnomount not both)
          # Unknown keys (e.g. typos like `bluetoth`) are an evaluation error, and
          # values must be booleans, so a mistake can't silently select base.bpf.
          pathFor =
            attrs:
            let
              unknown = lib.subtractLists allFlags (builtins.attrNames attrs);
              nonBool = lib.filter (f: !builtins.isBool attrs.${f}) (builtins.attrNames attrs);
              both = lib.all (f: attrs.${f} or false == true) flatnixFlags;
            in
            assert lib.assertMsg (unknown == [ ])
              "flatnix-seccomp-filters.pathFor: unknown flag(s) ${lib.concatStringsSep ", " unknown}; expected a subset of ${lib.concatStringsSep ", " allFlags}";
            assert lib.assertMsg (
              nonBool == [ ]
            ) "flatnix-seccomp-filters.pathFor: flag(s) ${lib.concatStringsSep ", " nonBool} must be booleans";
            assert lib.assertMsg (
              !both
            ) "flatnix-seccomp-filters.pathFor: userns and nsnomount exclude each other";
            "${drv}/${nameOf (lib.filter (f: attrs.${f} or false) allFlags)}.bpf";
        };
      }
      ''
        mkdir -p $out/pfc $out/stacked/pfc
        ${commands}
        ${stackedCommands}
        n=$(ls $out/*.bpf | wc -l)
        if [ "$n" != 48 ]; then echo "expected 48 filters, got $n" >&2; exit 1; fi
        for f in $out/*.bpf $out/stacked/*.bpf; do
          s=$(stat -c %s "$f")
          # BPF programs are arrays of 8-byte sock_filter structs
          if [ "$s" -eq 0 ] || [ $((s % 8)) -ne 0 ]; then echo "bad filter $f ($s bytes)" >&2; exit 1; fi
        done
      '';
in
drv
