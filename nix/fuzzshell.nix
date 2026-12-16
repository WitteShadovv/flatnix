# SPDX-License-Identifier: GPL-3.0-or-later
#
# The fuzzing shell (launcher/fuzz/README.md): cargo-fuzz with the same
# stable Rust as the default shell. cargo-fuzz instruments with rustc flags
# that only nightly accepts; RUSTC_BOOTSTRAP=1 lets this rustc take them.
# No sanitizer runtime is needed (the targets run with `-s none`). GLib
# and pkg-config: the differential targets of feature `glib`.
#
#   nix develop .#fuzz -c launcher/fuzz/run.sh 60
{ pkgs }:
pkgs.mkShell {
  packages = with pkgs; [
    rustc
    cargo
    cargo-fuzz
    pkg-config
    glib
  ];
  RUSTC_BOOTSTRAP = "1";
}
