# SPDX-License-Identifier: LGPL-2.1-or-later
#
# shellcheck shell=bash
# Shared helpers for the run-*.sh wrappers. Source, don't execute.

PROBE_HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# The real home, so the probe checks it even if a sandbox rewrites $HOME.
export PROBE_HOST_HOME=${PROBE_HOST_HOME:-$HOME}

# Resolve the probe binary: $PROBE, else build it via package.nix.
probe_bin() {
  if [[ -n "${PROBE:-}" ]]; then
    echo "$PROBE"
  else
    "$PROBE_HERE/build.sh"
  fi
}

# Start a throwaway host listener (TCP on 127.0.0.1 + abstract unix socket)
# so the probe can tell whether it shares the host network namespace.
# Exports PROBE_HOST_TCP / PROBE_HOST_ABSTRACT and sets LISTENER_PID.
start_host_listener() {
  local fifo port
  fifo=$(mktemp -u "${TMPDIR:-/tmp}/probe-listener.XXXXXX")
  mkfifo "$fifo"
  python3 -I - "$fifo" <<'PY' &
import os, socket, sys, threading
tcp = socket.socket(); tcp.bind(("127.0.0.1", 0)); tcp.listen(16)
name = "flatnix-probe-%d" % os.getpid()
ab = socket.socket(socket.AF_UNIX); ab.bind("\0" + name); ab.listen(16)
with open(sys.argv[1], "w") as f:
    f.write("%d %s\n" % (tcp.getsockname()[1], name))
def serve(s):
    while True:
        c, _ = s.accept(); c.close()
threading.Thread(target=serve, args=(ab,), daemon=True).start()
serve(tcp)
PY
  LISTENER_PID=$!
  read -r port PROBE_HOST_ABSTRACT < "$fifo"
  rm -f "$fifo"
  export PROBE_HOST_TCP="127.0.0.1:$port" PROBE_HOST_ABSTRACT
  trap 'kill "$LISTENER_PID" 2>/dev/null || true' EXIT
}

# Copy the probe into a fresh directory that holds nothing else, so exposing
# that directory to a sandbox exposes only the probe.
stage_probe() {
  local src=$1 dir
  dir=$(mktemp -d "${PROBE_STAGE_DIR:-${TMPDIR:-/tmp}}/flatnix-probe.XXXXXX")
  install -m 0755 "$src" "$dir/probe"
  echo "$dir"
}

# Inside controlled-env.sh, the unsandboxed baselines (run-host.sh,
# run-bwrap.sh) must not see or connect to the real desktop: the real /tmp
# (X11 sockets, app sockets) and the real /run/user/$UID (session bus,
# Wayland, pipewire) are replaced by the controlled environment's. Prints
# bwrap arguments, NUL-separated; nothing outside controlled-env.sh.
# usage: desktop_mask_args [--bind|--ro-bind]   (how to bind the replacements)
desktop_mask_args() {
  [[ -n "${CONTROLLED_ENV:-}" ]] || return 0
  local uid rt b=${1:---bind}
  uid=$(id -u); rt=/run/user/$uid
  printf '%s\0' --tmpfs /tmp "$b" "$CONTROLLED_ENV" "$CONTROLLED_ENV" \
    "$b" "$XDG_RUNTIME_DIR" "$rt" --setenv XDG_RUNTIME_DIR "$rt" \
    --setenv DBUS_SESSION_BUS_ADDRESS "unix:path=$rt/bus"
}
