# SPDX-License-Identifier: GPL-3.0-or-later
#
# checks.<system>.proxy-flatpak-oracle: the Flatpak side of `proxy-parity`
# (tests/proxy_parity.py flatpak_args, a port of flatpak-run-dbus.c) gives
# the xdg-dbus-proxy rules, and the unfiltered buses, that nixpkgs' own
# `flatpak run` gives for the same metadata (tests/proxy_oracle.py says how).
#
# The build makes a throwaway user installation with a synthetic runtime and
# one synthetic app per case, installs them from a local OSTree repository,
# and runs `flatpak run` for each app with FLATPAK_BWRAP pointing at
# tests/proxy_oracle_bwrap.py. A private dbus-daemon is the session bus, so
# that Flatpak also sets up the accessibility bus (AT_SPI_BUS_ADDRESS is
# exported, so it needs no org.a11y.Bus). Nothing needs the network or a
# real bwrap.
#
# A flatpak update that changes the proxy rules fails here with each app and
# bus that differs: port the change to flatpak_args (and to the launcher, if
# flatnix should follow it).
{
  runCommand,
  flatpak,
  python3,
  dbus,
  db,
  flatpakArch,
}:
let
  runtimeId = "org.flatnix.OraclePlatform";
  runtimeRef = "${runtimeId}/${flatpakArch}/1";
in
runCommand "flatnix-proxy-flatpak-oracle"
  {
    nativeBuildInputs = [
      flatpak
      python3
      dbus
    ];
    flatpakVersion = flatpak.version;
  }
  ''
    export HOME=$TMPDIR/home XDG_RUNTIME_DIR=$TMPDIR/run
    export FLATPAK_USER_DIR=$TMPDIR/user FLATPAK_SYSTEM_DIR=$TMPDIR/system FLATPAK_CONFIG_DIR=$TMPDIR/config
    mkdir -p "$HOME" "$FLATPAK_USER_DIR" "$FLATPAK_SYSTEM_DIR" "$FLATPAK_CONFIG_DIR"
    mkdir -m 0700 "$XDG_RUNTIME_DIR"
    export FLATPAK_TRIGGERSDIR=$TMPDIR/triggers
    mkdir "$FLATPAK_TRIGGERSDIR"
    oracle=${./proxy_oracle.py} parity=${./proxy_parity.py}

    python3 -I -B $oracle apps --db ${db}/share/flatnix/flathub-permissions.json \
      --parity $parity --out cases --arch ${flatpakArch} \
      --runtime-id ${runtimeId} --runtime-ref ${runtimeRef} > /dev/null
    flatpak build-export --arch=${flatpakArch} --runtime repo cases/runtime 1 > /dev/null
    apps=()
    for d in cases/apps/*; do
      apps+=("$(basename "$d")")
      flatpak build-export --arch=${flatpakArch} repo "$d" stable > /dev/null
    done
    flatpak --user remote-add --no-gpg-verify oracle "file://$PWD/repo"
    flatpak --user install --noninteractive -y oracle ${runtimeRef} > /dev/null
    flatpak --user install --noninteractive -y oracle "''${apps[@]/%///stable}" > /dev/null

    # the session bus, so that Flatpak sets up the accessibility bus too
    cat > bus.conf <<EOF
    <!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
     "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
    <busconfig><type>session</type><listen>unix:path=$TMPDIR/bus</listen>
    <auth>EXTERNAL</auth><policy context="default"><allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
    EOF
    dbus-daemon --config-file bus.conf --fork --print-pid > daemon.pid
    for _ in $(seq 50); do [ -S "$TMPDIR/bus" ] && break; sleep 0.1; done

    export DBUS_SESSION_BUS_ADDRESS=unix:path=$TMPDIR/bus
    export DBUS_SYSTEM_BUS_ADDRESS=unix:path=/flatnix-oracle/system_bus_socket
    export AT_SPI_BUS_ADDRESS=unix:path=/flatnix-oracle/at-spi-bus
    export FLATPAK_DBUSPROXY=/flatnix-oracle/xdg-dbus-proxy
    # each run with a fake bwrap of its own (FLATPAK_BWRAP)
    python3 -I -B $oracle run --apps cases/apps.json --captures captures \
      --fake ${./proxy_oracle_bwrap.py} --jobs "$NIX_BUILD_CORES"
    kill "$(cat daemon.pid)"

    if ! python3 -I -B $oracle compare --parity $parity --apps cases/apps.json \
      --captures captures --session-socket "$TMPDIR/bus" \
      --flatpak-version "$flatpakVersion" | tee $out; then
      echo >&2
      echo "proxy-flatpak-oracle: tests/proxy_parity.py flatpak_args no longer gives the proxy rules of" >&2
      echo "flatpak $flatpakVersion (the lines with FAIL above). Port the change to flatpak_args, update the" >&2
      echo "Flatpak version it names, and decide whether the launcher follows (docs/architecture.md §7)." >&2
      exit 1
    fi
  ''
