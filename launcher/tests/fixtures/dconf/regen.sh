#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Regenerate the GVDB fixture the dconf reader's tests read
# (launcher/tests/dconf_fixture.rs): `dconf compile` writes site.gvdb from
# the key files in site.d, and dconf itself (DCONF_PROFILE with that file
# as a file-db, after an absent user database) reads every key back,
# printed as `g_variant_print(v, TRUE)`, and lists the locks into
# expected.txt. Needs dconf: `nix shell nixpkgs#dconf -c ./regen.sh`.
set -euo pipefail
cd "$(dirname "$0")"
dconf compile site.gvdb site.d
profile=$(mktemp)
# the user database resolves below XDG_CONFIG_HOME: an empty directory,
# so nothing of the machine's own dconf settings reaches the fixture
XDG_CONFIG_HOME=$(mktemp -d)
export XDG_CONFIG_HOME
trap 'rm -f "$profile"; rm -rf "$XDG_CONFIG_HOME"' EXIT
# a writable (absent) user database first, as in a real profile: dconf
# reports locks only then
printf "user-db:flatnix-regen-absent\nfile-db:%s/site.gvdb\n" "$PWD" > "$profile"
{
  for dir in /org/example/App/ /org/example/App/sub/ /org/example/Other/; do
    for key in $(DCONF_PROFILE=$profile dconf list "$dir" | grep -v '/$' | LC_ALL=C sort); do
      printf '%s%s=%s\n' "$dir" "$key" "$(DCONF_PROFILE=$profile dconf read "$dir$key")"
    done
  done
  echo "locks:"
  DCONF_PROFILE=$profile dconf list-locks /org/example/ | LC_ALL=C sort
} > expected.txt
