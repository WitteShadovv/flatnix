# SPDX-License-Identifier: LGPL-2.1-or-later
#
# Pre-generated Flatpak seccomp filters for every combination of
# {devel, multiarch, bluetooth, canbus} (16 files), so wrappers can do
#
#   bwrap ... --seccomp 3 3< ${filters}/<name>.bpf
#
# with no runtime generation. File naming:
#   base.bpf                        (no flags)
#   <flag>[-<flag>...].bpf          flags in the fixed order
#                                   devel, multiarch, bluetooth, canbus
# e.g. devel-multiarch.bpf, bluetooth-canbus.bpf, devel-multiarch-bluetooth-canbus.bpf
#
# Nix helper: `filters.passthru.pathFor { devel = true; bluetooth = true; }`
# returns the store path string of the matching .bpf.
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

  # All 16 subsets of flagOrder, preserving order.
  subsets = lib.foldr (f: acc: acc ++ map (s: [ f ] ++ s) acc) [ [ ] ] flagOrder;

  nameOf = flags: if flags == [ ] then "base" else lib.concatStringsSep "-" flags;

  # Re-sort a subset into canonical order.
  canonical = flags: lib.filter (f: lib.elem f flags) flagOrder;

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

  drv =
    runCommand "flatnix-seccomp-filters"
      {
        nativeBuildInputs = [ flatnix-seccomp-gen-build ];
        passthru = {
          inherit flagOrder flatpakArch;
          names = map (s: nameOf (canonical s)) subsets;
          generator = flatnix-seccomp-gen;
          # pathFor { devel ? false, multiarch ? false, bluetooth ? false, canbus ? false }
          # Unknown keys (e.g. typos like `bluetoth`) are an evaluation error, and
          # values must be booleans, so a mistake can't silently select base.bpf.
          pathFor =
            attrs:
            let
              unknown = lib.subtractLists flagOrder (builtins.attrNames attrs);
              nonBool = lib.filter (f: !builtins.isBool attrs.${f}) (builtins.attrNames attrs);
            in
            assert lib.assertMsg (unknown == [ ])
              "flatnix-seccomp-filters.pathFor: unknown flag(s) ${lib.concatStringsSep ", " unknown}; expected a subset of ${lib.concatStringsSep ", " flagOrder}";
            assert lib.assertMsg (
              nonBool == [ ]
            ) "flatnix-seccomp-filters.pathFor: flag(s) ${lib.concatStringsSep ", " nonBool} must be booleans";
            "${drv}/${nameOf (lib.filter (f: attrs.${f} or false) flagOrder)}.bpf";
        };
      }
      ''
        mkdir -p $out/pfc
        ${commands}
        n=$(ls $out/*.bpf | wc -l)
        if [ "$n" != 16 ]; then echo "expected 16 filters, got $n" >&2; exit 1; fi
        for f in $out/*.bpf; do
          s=$(stat -c %s "$f")
          # BPF programs are arrays of 8-byte sock_filter structs
          if [ "$s" -eq 0 ] || [ $((s % 8)) -ne 0 ]; then echo "bad filter $f ($s bytes)" >&2; exit 1; fi
        done
      '';
in
drv
