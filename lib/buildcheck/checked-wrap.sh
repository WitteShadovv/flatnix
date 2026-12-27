# SPDX-License-Identifier: GPL-3.0-or-later
# shellcheck shell=bash
#
# The builder of every wrapper (package.nix sets $check and `-e`).
# usage: flatnix-checked-wrap <flatnix-mkprofile> warning|error

"$1" wrap --manifest manifest.json

# Whatever ends the check, a build that is set to "warning" goes on. The shell's
# own message about a killed program goes to /dev/null.
status=0
{ "${check:?}" "$NIX_ATTRS_JSON_FILE" manifest.json --findings "$2" 2>&3; } \
  3>&2 2>/dev/null || status=$?
case $2:$status in
  *:0) ;;
  error:1) exit 1 ;; # it has printed its findings
  *)
    echo "flatnix-build-check: warning: the check ended early (status $status)." \
      "It did not check all of this wrapper." >&2
    [ "$2" = warning ]
    ;;
esac
