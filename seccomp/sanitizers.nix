# SPDX-License-Identifier: GPL-3.0-or-later
#
# The seccomp generator built with AddressSanitizer and UndefinedBehavior-
# Sanitizer, run for every filter of filters.nix (each output must be
# byte-identical to the normal build's; the flags come from the file
# names), for each arch with the output variants, and over the CLI's error
# paths. Any sanitizer report fails the build. `just seccomp-sanitizers`;
# the weekly fuzz workflow runs it (launcher/fuzz/README.md).
#
# Call with `pkgs.callPackage ./sanitizers.nix { }`.
{
  lib,
  runCommand,
  callPackage,
  stdenv,
  flatnix-seccomp-gen ? callPackage ./package.nix { },
  flatnix-seccomp-filters ? callPackage ./filters.nix { },
}:

let
  sanitized = flatnix-seccomp-gen.overrideAttrs (_: {
    pname = "flatnix-seccomp-gen-sanitized";
    dontStrip = true;
    # _FORTIFY_SOURCE and the sanitizers do not mix
    hardeningDisable = [ "fortify" ];
    buildPhase = ''
      runHook preBuild
      $CC -O1 -g -fno-omit-frame-pointer -fsanitize=address,undefined -fno-sanitize-recover=all \
        -Wall -Wextra -Wno-missing-field-initializers -Werror=implicit-function-declaration \
        -o flatnix-seccomp-gen src/flatnix-seccomp-gen.c \
        $(''${PKG_CONFIG:-pkg-config} --cflags --libs libseccomp)
      runHook postBuild
    '';
  });
  arch =
    if stdenv.hostPlatform.isx86_64 then
      "x86_64"
    else if stdenv.hostPlatform.isAarch64 then
      "aarch64"
    else
      throw "flatnix-seccomp-sanitizers: x86_64 and aarch64 only";
in
runCommand "flatnix-seccomp-sanitizers"
  {
    nativeBuildInputs = [ sanitized ];
    passthru.generator = sanitized;
    meta.platforms = lib.platforms.linux;
  }
  ''
    export ASAN_OPTIONS=detect_leaks=1:halt_on_error=1 UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1
    gen=flatnix-seccomp-gen
    fail=0
    # rc and stderr of one run; a sanitizer report is a failure whatever the rc
    run() { # want_rc args...
      local want=$1; shift
      local rc=0
      "$gen" "$@" >out 2>err || rc=$?
      if grep -qE 'Sanitizer|runtime error' err; then
        echo "sanitizer report for $*:"; cat err; fail=1
      elif [ "$rc" != "$want" ]; then
        echo "rc $rc (want $want) for $*:"; cat err; fail=1
      fi
    }
    for f in ${flatnix-seccomp-filters}/*.bpf; do
      name=$(basename "$f" .bpf)
      args=()
      if [ "$name" != base ]; then
        for flag in ''${name//-/ }; do args+=("--$flag"); done
      fi
      run 0 --arch ${arch} "''${args[@]}" -o "$name.bpf"
      cmp "$name.bpf" "$f" || { echo "$name.bpf differs from the normal build's"; fail=1; }
    done
    # the stacked filter of hardening.ioUring = "deny"
    run 0 --arch ${arch} --no-io-uring -o no-io-uring.bpf
    cmp no-io-uring.bpf ${flatnix-seccomp-filters}/stacked/no-io-uring.bpf || { echo "no-io-uring.bpf differs from the normal build's"; fail=1; }
    run 2 --no-io-uring --multiarch -o x
    for a in x86_64 i386 aarch64 arm none; do
      for extra in "" --personality-linux32 --pfc -v "--devel --multiarch --bluetooth --canbus --userns --pfc -v" \
        "--devel --multiarch --bluetooth --canbus --nsnomount --pfc -v" "--no-io-uring --pfc -v" --no-io-uring; do
        # shellcheck disable=SC2086
        run 0 --arch "$a" $extra -o x
      done
    done
    run 0 --arch ${arch} --no-native-arch -o x
    run 2 --arch none --no-native-arch -o x
    run 2 --arch
    run 2 --arch x86-64 -o x
    run 2 foo -o x
    run 2 --bogus
    run 2 --userns --nsnomount -o x
    run 2 -o
    run 1 -o /dev/full
    run 1 --pfc -o /dev/full
    run 1 -o nonexistent/x
    run 0 -h
    [ "$fail" = 0 ]
    touch $out
  ''
