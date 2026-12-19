# SPDX-License-Identifier: GPL-3.0-or-later
#
# probe32.c as a static i386 program without a C library (no libc for
# i386 to build or substitute): the i386 half of seccomp-behaviour
# (tests/run.sh, FLATNIX_SECCOMP_PROBE32). Call with
# `pkgs.pkgsi686Linux.callPackage ./probe32.nix { }`.
{ stdenv }:

stdenv.mkDerivation {
  name = "flatnix-seccomp-probe32";
  dontUnpack = true;
  # no stack protector, no PIE: nothing here may need a C library
  hardeningDisable = [ "all" ];
  buildPhase = ''
    runHook preBuild
    $CC -m32 -O1 -ffreestanding -fno-builtin -fno-stack-protector -fno-pic -fno-pie -no-pie \
      -static -nostdlib -Wall -Wextra -Werror -o probe32 ${./probe32.c}
    runHook postBuild
  '';
  installPhase = ''
    runHook preInstall
    install -Dm755 probe32 $out/bin/flatnix-seccomp-probe32
    runHook postInstall
  '';
  meta.platforms = [ "i686-linux" ];
}
