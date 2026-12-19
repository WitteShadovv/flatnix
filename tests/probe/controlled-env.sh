#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Run a command in a minimal, throwaway session so that probe reports capture
# the sandbox definition and as little of the real desktop as possible.
#
# usage: controlled-env.sh CMD [ARGS...]
#
# The command runs under `env -i` with:
#   HOME, XDG_RUNTIME_DIR (0700), XDG_CACHE_HOME/CONFIG/DATA/STATE_HOME, TMPDIR
#                 fresh directories under one work dir (deleted afterwards)
#   session bus   a private dbus-daemon on $XDG_RUNTIME_DIR/bus with no
#                 activatable services (so nothing on the real session bus is
#                 seen or started, and no portal can show UI)
#   sockets       listening stand-ins for pulse/native, pipewire-0 and
#                 gnupg/S.gpg-agent in the private runtime dir, and a canary
#                 socket no sandbox may reach
#   home          canary files in ~/.ssh, ~/Documents, ~/Downloads, ...
#   Wayland       a private headless weston ($WAYLAND_DISPLAY in the private
#                 runtime dir); DISPLAY and XAUTHORITY are unset, so nothing
#                 can reach the real X11/Wayland session
#   PATH          only the directories of the tools the harness needs
#   LANG=C.UTF-8, USER/LOGNAME, PROBE (prebuilt static probe), FLATPAK_USER_DIR
#                 and FLATNIX_RUN / FLATNIX_REPO when set by the caller
#
# What stays host-wide: the system bus, /etc, /proc, /sys, the kernel, and
# the real /tmp and /run/user/$UID *as seen by unsandboxed probes*
# (run-host.sh, run-bwrap.sh). scrub.py reduces that ambient state to
# allowlisted names and counts. Flatpak and flatnix runs create their instance
# directories in the private runtime dir, never in the real one.
#
# Environment knobs (read from the caller):
#   WESTON=/path/to/weston   default: `nix build nixpkgs#weston`
#   PROBE_EXTERNAL=host:port outbound TCP test target (default: off)
#   CONTROLLED_KEEP=1        keep the work dir (prints its path)
#   CONTROLLED_BASE=DIR      where to create the work dir (default $TMPDIR or /tmp)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
[[ $# -ge 1 ]] || { sed -n '2,30p' "$0" >&2; exit 2; }

PROBE=${PROBE:-$("$here/build.sh")}
WESTON=${WESTON:-$(nix build --no-link --print-out-paths nixpkgs#weston)/bin/weston}
[[ "$WESTON" == */bin/weston ]] || WESTON=$WESTON/bin/weston

base=${CONTROLLED_BASE:-${TMPDIR:-/tmp}}
work=$(mktemp -d "$base/probe-env.XXXXXX")
mkdir -p "$work"/{home,run,cache,config,data,state,tmp}
chmod 0700 "$work/run"
# Canaries: the probe's home checks (exists/readable/listing of ~/.ssh,
# ~/Documents, ...) only mean something if those directories hold a file.
for d in .ssh .gnupg .config .local/share .mozilla Desktop Documents Downloads Music Pictures Videos; do
  mkdir -p "$work/home/$d"
  echo canary > "$work/home/$d/probe-canary"
done
echo "# probe canary" > "$work/home/.bashrc"
chmod 0700 "$work/home/.ssh" "$work/home/.gnupg"

# PATH: the directories of the tools the harness needs, nothing else.
pathdirs=()
for t in bash env mktemp install sed grep python3 bwrap flatpak dbus-daemon; do
  p=$(command -v "$t" 2>/dev/null) || continue
  d=$(dirname "$(readlink -f "$p")")
  [[ " ${pathdirs[*]-} " == *" $d "* ]] || pathdirs+=("$d")
done
cleanpath=$(IFS=:; echo "${pathdirs[*]}")

dbus_conf=$work/session.conf
cat > "$dbus_conf" <<EOF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=$work/run/bus</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
EOF

pids=()
cleanup() {
  local rc=$?
  for p in "${pids[@]-}"; do [[ -n "$p" ]] && kill "$p" 2>/dev/null || true; done
  for p in "${pids[@]-}"; do [[ -n "$p" ]] && wait "$p" 2>/dev/null || true; done
  # a document portal (if a caller started one) leaves a fuse mount behind
  if mountpoint -q "$work/run/doc" 2>/dev/null; then fusermount3 -u "$work/run/doc" 2>/dev/null || true; fi
  if [[ "${CONTROLLED_KEEP:-}" == 1 ]]; then
    echo "controlled-env: kept $work" >&2
  else
    chmod -R u+rwX "$work" 2>/dev/null || true
    rm -rf "$work"
  fi
  exit "$rc"
}
trap cleanup EXIT INT TERM

envi=(env -i
  HOME="$work/home" USER="$(id -un)" LOGNAME="$(id -un)" LANG=C.UTF-8 PATH="$cleanpath"
  XDG_RUNTIME_DIR="$work/run" XDG_CACHE_HOME="$work/cache" XDG_CONFIG_HOME="$work/config"
  XDG_DATA_HOME="$work/data" XDG_STATE_HOME="$work/state" TMPDIR="$work/tmp"
  DBUS_SESSION_BUS_ADDRESS="unix:path=$work/run/bus")

"${envi[@]}" dbus-daemon --nofork --nopidfile --config-file="$dbus_conf" &
pids+=($!)
# Listening stand-ins for the sockets a desktop session has, so that socket
# permissions (pulseaudio, pipewire, gpg-agent) are actually exercised, plus
# a canary no sandbox should reach (sockets.runtime_dir_scan). They accept
# and close; nothing real is behind them.
mkdir -p "$work/run/pulse" "$work/run/gnupg"
chmod 0700 "$work/run/gnupg"
"${envi[@]}" python3 -I -c '
import socket, sys, threading
def serve(path):
    s = socket.socket(socket.AF_UNIX); s.bind(path); s.listen(8)
    while True:
        s.accept()[0].close()
for p in sys.argv[2:]:
    threading.Thread(target=serve, args=(p,), daemon=True).start()
serve(sys.argv[1])
' "$work/run/probe-canary.sock" "$work/run/pulse/native" "$work/run/pipewire-0" "$work/run/gnupg/S.gpg-agent" &
pids+=($!)
sock=flatnix-test-$$
"${envi[@]}" "$WESTON" --backend=headless --socket="$sock" --idle-time=0 >"$work/weston.log" 2>&1 &
pids+=($!)
# every socket above: a missing stand-in would make a socket check pass
# because nothing listens, not because the sandbox hides it
want=("$work/run/bus" "$work/run/$sock" "$work/run/probe-canary.sock" "$work/run/pulse/native"
  "$work/run/pipewire-0" "$work/run/gnupg/S.gpg-agent")
missing() {
  local s
  for s in "${want[@]}"; do [[ -S "$s" ]] || echo "$s"; done
}
for _ in $(seq 100); do
  [[ -z "$(missing)" ]] && break
  sleep 0.1
done
if [[ -n "$(missing)" ]]; then
  echo "controlled-env: WAIT-TIMEOUT: not listening after 10 s: $(missing | tr "\n" " ")" >&2
  cat "$work/weston.log" >&2
  exit 1
fi

# PROBE_HOST_HOME: the probe also checks the real home (stat/access/opendir
# only; scrub.py keeps no names from it), so a sandbox that exposes it is seen.
real_home=$(python3 -I -c 'import os, pwd; print(pwd.getpwuid(os.getuid()).pw_dir)')
extra=(PROBE="$PROBE" WAYLAND_DISPLAY="$sock" CONTROLLED_ENV="$work" PROBE_HOST_HOME="$real_home")
# no outbound connection to the internet unless asked for (PROBE_EXTERNAL=host:port)
extra+=(PROBE_EXTERNAL="${PROBE_EXTERNAL:-off}")
for v in FLATPAK_USER_DIR FLATNIX_RUN FLATNIX_REPO PROBE_LABEL; do
  [[ -n "${!v:-}" ]] && extra+=("$v=${!v}")
done
"${envi[@]}" "${extra[@]}" "$@"
