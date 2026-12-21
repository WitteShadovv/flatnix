# SPDX-License-Identifier: GPL-3.0-or-later
#
# The package of vm-flatnix-run's test flake (imperative-run.nix), shaped
# as an arbitrary flake could ship it: it claims a Flathub app's desktop ID
# and program name (org.gnome.Calculator, gnome-calculator), which an
# installed package with corroborating names would be matched to. The same
# expression is built on the host (in the VM's store) and evaluated in the
# VM by `flatnix run`, so the VM needs no network.
#
# bin/gnome-calculator prints its arguments, /.flatpak-info and whether the
# home directory's secret.txt (helpers.py start_session) is visible; with
# `hold` it waits for $XDG_DATA_HOME/vmtest-release (at most 120 s).
{
  runCommand,
  bash,
  coreutils,
}:
runCommand "flatnix-vmtest-imperative-1" { meta.mainProgram = "gnome-calculator"; } ''
  mkdir -p $out/bin $out/share/applications
  cat > $out/bin/gnome-calculator <<'EOS'
  #!${bash}/bin/bash
  echo "ARGS:$*"
  echo "INFO-BEGIN"
  ${coreutils}/bin/cat /.flatpak-info
  echo "INFO-END"
  if [ -e "$HOME/secret.txt" ]; then echo "SECRET:visible"; else echo "SECRET:hidden"; fi
  if [ "''${1:-}" = hold ]; then
    echo "HOLDING" >&2
    for _ in $(${coreutils}/bin/seq 600); do
      [ -e "$XDG_DATA_HOME/vmtest-release" ] && break
      ${coreutils}/bin/sleep 0.2
    done
  fi
  echo "DONE"
  EOS
  chmod 0755 $out/bin/gnome-calculator
  cat > $out/share/applications/org.gnome.Calculator.desktop <<'EOS'
  [Desktop Entry]
  Type=Application
  Name=Calculator
  Exec=gnome-calculator
  EOS
''
