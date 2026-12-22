# SPDX-License-Identifier: GPL-3.0-or-later
#
# checks.<system>.seccomp-flatpak-parity: the 16 Flatpak filters that
# flatnix builds (base.bpf and every combination of devel, multiarch,
# bluetooth, canbus) must be byte-identical to the BPF that nixpkgs' own
# `flatpak run` hands to bwrap, with the same libseccomp.
#
# The build makes a throwaway user installation with a synthetic runtime and
# app (no files, no ldconfig, so Flatpak skips the ld.so cache), installs
# them from a local OSTree repository, and runs tests/compare-with-flatpak.sh
# against it: `flatpak run --allow=X/--disallow=X ...` with a fake bwrap that
# saves the --seccomp file descriptor and runs nothing. Nothing needs the
# network, a session bus or a real bwrap.
#
# A flatpak or libseccomp update that makes the two differ fails here with
# the name of each filter that differs. Defined for x86_64 and aarch64
# (tests/flake-checks.nix); seccomp/README.md, "Comparison with Flatpak",
# says what is and is not compared.
{
  lib,
  runCommand,
  flatpak,
  python3,
  filters,
  generator,
}:
let
  inherit (filters.passthru) flatpakArch;

  libseccompOf =
    drv:
    let
      found = lib.filter (d: (d.pname or "") == "libseccomp") (drv.buildInputs or [ ]);
    in
    assert lib.assertMsg (
      builtins.length found == 1
    ) "seccomp-flatpak-parity: ${drv.name} has no single libseccomp build input";
    builtins.head found;
  ours = libseccompOf generator;
  theirs = libseccompOf flatpak;

  runtimeId = "org.flatnix.ParityPlatform";
  appId = "org.flatnix.ParityProbe";
  runtimeRef = "${runtimeId}/${flatpakArch}/1";
in
assert lib.assertMsg (
  flatpakArch != null
) "seccomp-flatpak-parity: the filters have no Flatpak arch on this platform";
# Byte identity is only expected with the same libseccomp (README.md, Limits).
assert lib.assertMsg (ours.outPath == theirs.outPath)
  "seccomp-flatpak-parity: flatnix-seccomp-gen uses ${ours.name}, but flatpak uses ${theirs.name}; the comparison needs the same libseccomp";
runCommand "flatnix-seccomp-flatpak-parity"
  {
    nativeBuildInputs = [
      (lib.getBin flatpak)
      python3
    ];
    flatpakVersion = flatpak.version;
    libseccompVersion = ours.version;
  }
  ''
    export HOME=$TMPDIR/home XDG_RUNTIME_DIR=$TMPDIR/run
    export FLATPAK_USER_DIR=$TMPDIR/user FLATPAK_SYSTEM_DIR=$TMPDIR/system FLATPAK_CONFIG_DIR=$TMPDIR/config
    mkdir -p "$HOME" "$FLATPAK_USER_DIR" "$FLATPAK_SYSTEM_DIR" "$FLATPAK_CONFIG_DIR"
    mkdir -m 0700 "$XDG_RUNTIME_DIR"
    unset DBUS_SESSION_BUS_ADDRESS DBUS_SYSTEM_BUS_ADDRESS
    # no triggers: installing then runs no bwrap at all
    export FLATPAK_TRIGGERSDIR=$TMPDIR/triggers
    mkdir "$FLATPAK_TRIGGERSDIR"

    mkdir -p rt/files rt/usr app/files app/export
    cat > rt/metadata <<EOF
    [Runtime]
    name=${runtimeId}
    runtime=${runtimeRef}
    sdk=${runtimeRef}
    EOF
    cat > app/metadata <<EOF
    [Application]
    name=${appId}
    runtime=${runtimeRef}
    sdk=${runtimeRef}
    command=true
    EOF
    flatpak build-export --arch=${flatpakArch} --runtime repo rt 1 > /dev/null
    flatpak build-export --arch=${flatpakArch} repo app stable > /dev/null
    flatpak --user remote-add --no-gpg-verify parity "file://$PWD/repo"
    flatpak --user install --noninteractive -y parity ${runtimeRef} > /dev/null
    flatpak --user install --noninteractive -y parity ${appId}//stable > /dev/null

    if ! bash ${./compare-with-flatpak.sh} ${filters} ${appId} | tee $out; then
      echo >&2
      echo "seccomp-flatpak-parity: flatnix's filters are not byte-identical to what flatpak $flatpakVersion" >&2
      echo "hands to bwrap (libseccomp $libseccompVersion, ${flatpakArch}); see the lines with DIFFERS above." >&2
      echo "A flatpak update may have changed setup_seccomp() (port the change to seccomp/src and" >&2
      echo "update the pinned commit in seccomp/README.md), or a libseccomp update affects the" >&2
      echo "port and Flatpak's code differently (seccomp/README.md, Limits)." >&2
      exit 1
    fi
  ''
