# SPDX-License-Identifier: GPL-3.0-or-later
#
# zypak (https://github.com/refi64/zypak, BSD-3-Clause) for Chromium and
# Electron apps in zypak mode (docs/spawn.md 6), plus flatnix's entry into it
# (./flatnix-zypak-exec.c, GPL-3.0-or-later):
#
#   bin/zypak-helper, bin/zypak-sandbox, bin/zypak-wrapper   upstream zypak
#   lib/libzypak-preload-*.so                                 upstream zypak
#   bin/flatnix-zypak-launch                                  the profile's command.wrapper
#   lib/libflatnix-zypak-exec.so                              exec hook for nixpkgs' wrapper scripts
#
# Patches (offered upstream under zypak's licence):
#   0001  glibc >= 2.33 exports stat/stat64/fstatat/fstatat64 and binaries
#         built against it (nixpkgs' Chromium and Electron) no longer call
#         __xstat64, so the setuid helper check failed; the child preload
#         also covers open and the _FORTIFY_SOURCE __open*_2 variants.
#   0002  every path with the sandbox helper's file name counts as the
#         helper, not only the first one seen: Chromium probes
#         <exe dir>/chrome-sandbox before it uses CHROME_DEVEL_SANDBOX, which
#         nixpkgs' Electron points at another copy of the helper.
{
  lib,
  stdenv,
  fetchFromGitHub,
  pkg-config,
  dbus,
  systemdLibs,
}:

let
  nickle = fetchFromGitHub {
    owner = "refi64";
    repo = "nickle";
    rev = "0ac7f5dbf659caa8d1d45cb57e942f2bc565da1e"; # pragma: allowlist secret
    hash = "sha256-2nANcFCNlZwMe6CzsQrpi8lVc3QIWy1vY06E6mpFxNE="; # pragma: allowlist secret
  };
in
stdenv.mkDerivation (finalAttrs: {
  pname = "flatnix-zypak";
  version = "2025.09";

  src = fetchFromGitHub {
    owner = "refi64";
    repo = "zypak";
    rev = "693a71c5ffa80ec9c9ce2ae03b1ccc493c698e53"; # pragma: allowlist secret
    hash = "sha256-vGGbEniVCNa3fvoIk2GxAZyS/OQVze9JMdXEJ1uu+bI="; # pragma: allowlist secret
  };

  patches = [
    ./patches/0001-preload-glibc-2.33-stat-and-open-symbols.patch
    ./patches/0002-preload-match-every-sandbox-helper-path.patch
  ];

  nativeBuildInputs = [ pkg-config ];
  buildInputs = [
    dbus
    systemdLibs
  ];

  postPatch = ''
    rmdir nickle
    cp -r ${nickle} nickle
    chmod -R u+w nickle
    # no .git in the source: the release string comes from the version
    substituteInPlace Makefile \
      --replace-fail '$(shell git describe --tags --dirty)' 'v${finalAttrs.version}-flatnix' \
      --replace-fail 'CXX := g++' 'CXX ?= g++'
    substituteInPlace zypak-wrapper.sh --replace-fail '#!/usr/bin/bash' '#!${stdenv.shell}'
  '';

  makeFlags = [ "CXX=${stdenv.cc.targetPrefix}c++" ];
  enableParallelBuilding = true;

  installPhase = ''
    runHook preInstall
    make install FLATPAK_DEST=$out
    # zypak-wrapper is a symlink to the script in Flatpak's layout
    rm -f $out/bin/zypak-wrapper
    mv $out/bin/zypak-wrapper.sh $out/bin/zypak-wrapper

    defs=(
      -DFLATNIX_ZYPAK_BIN="\"$out/bin\""
      -DFLATNIX_ZYPAK_LIB="\"$out/lib\""
      -DFLATNIX_ZYPAK_HOOK="\"$out/lib/libflatnix-zypak-exec.so\""
    )
    $CC -O2 -Wall -Wextra -Werror -fPIC -shared "''${defs[@]}" \
      -o $out/lib/libflatnix-zypak-exec.so ${./flatnix-zypak-exec.c} -ldl
    $CC -O2 -Wall -Wextra -Werror "''${defs[@]}" -DFLATNIX_ZYPAK_LAUNCH \
      -o $out/bin/flatnix-zypak-launch ${./flatnix-zypak-exec.c}
    runHook postInstall
  '';

  passthru.zypakRevision = finalAttrs.src.rev;

  meta = {
    description = "zypak (Chromium/Electron sandbox through the Flatpak Spawn portal) for flatnix";
    homepage = "https://github.com/refi64/zypak";
    license = [
      lib.licenses.bsd3
      lib.licenses.gpl3Plus
    ];
    platforms = lib.platforms.linux;
  };
})
