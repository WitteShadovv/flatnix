# SPDX-License-Identifier: GPL-3.0-or-later
#
# Tasks for local development and CI; `just` lists them. The tools come from
# the dev shell (`nix develop`, or direnv with .envrc).
#
# The file lists are the files git knows of, tracked or not (but not ignored),
# so new files are linted before their first commit. The flake itself only
# sees tracked files: `git add -N <file>` a new file before `nix build`.

# bash everywhere (Ubuntu's sh is dash: no brace expansion, no pipefail).
set shell := ["bash", "-euo", "pipefail", "-c"]

# The files of the tree (tracked or new, not ignored) matching the patterns after it.
files := "git ls-files --cached --others --exclude-standard --"
system := `nix eval --impure --raw --expr builtins.currentSystem`

# Every VM test (checks.<system>.<name>; tests/vm/README.md). nixos-basic is
# an alias of vm-sandbox and not repeated here.
vm_tests := "vm-basic vm-sandbox vm-sandbox-dbus-daemon vm-strict vm-process vm-wayland vm-gpu vm-sockets vm-theming vm-theming-qt vm-dbus-precedence-broker vm-dbus-precedence-dbus-daemon vm-electron vm-electron-inner-sandbox vm-fhs-env vm-steam-fhs vm-fhs-libs vm-x11-policy vm-landlock vm-landlock-unavailable vm-cli vm-cli-grants vm-spawn vm-spawn-intercept vm-zypak vm-zypak-off vm-userns vm-background vm-background-flatpak vm-home-manager-nixos vm-home-manager-standalone"

[private]
default:
    @{{ just_executable() }} --list --justfile {{ justfile() }}

# Format everything in place.
fmt:
    {{ files }} '*.nix' | xargs -r nixfmt
    {{ files }} '*.py' | xargs -r ruff format
    {{ files }} '*.py' | xargs -r ruff check --fix
    cargo fmt --manifest-path launcher/Cargo.toml --all
    {{ files }} '*.c' '*.h' ':!seccomp/src/flatpak-syscalls-private.h' | xargs -r clang-format -i

# Every linter over the whole tree, without rewriting anything (CI runs this).
lint: nix-lint py-lint rs-lint c-lint sh-lint actions-lint json-lint hygiene

# The file checks of .pre-commit-config.yaml that need no hook environment
# (CI does not run pre-commit): trailing whitespace and final newline (not in
# verbatim data), JSON and TOML syntax, shebang <-> executable bit.
hygiene:
    #!/usr/bin/env bash
    set -euo pipefail
    verbatim='^((lib/tests/fixtures/)?db/[^/]+\.json|tests/probe/reference/.*|LICENSE|seccomp/COPYING\..*|flake\.lock|launcher/Cargo\.lock)$'
    rc=0
    while IFS= read -r f; do
        [ -f "$f" ] && [ ! -L "$f" ] || continue
        grep -qI . "$f" || continue # binary or empty
        if [[ ! $f =~ $verbatim ]]; then
            if grep -qE '[[:blank:]]+$' "$f"; then echo "$f: trailing whitespace"; rc=1; fi
            if [ -n "$(tail -c1 "$f")" ]; then echo "$f: no final newline"; rc=1; fi
        fi
        first=$(head -c2 "$f")
        if [ "$first" = "#!" ] && [ ! -x "$f" ]; then echo "$f: shebang, not executable"; rc=1; fi
        if [ -x "$f" ] && [ "$first" != "#!" ]; then echo "$f: executable, no shebang"; rc=1; fi
    done < <({{ files }})
    {{ files }} '*.json' | xargs -r python3 -I -c 'import json, sys; [json.load(open(f)) for f in sys.argv[1:]]' || rc=1
    {{ files }} '*.toml' | xargs -r python3 -I -c 'import sys, tomllib; [tomllib.load(open(f, "rb")) for f in sys.argv[1:]]' || rc=1
    # the VM tests `just test-all` runs must be the ones CI runs
    ci=$(sed -n '/^  vm-tests-x86_64:/,/^  [a-z]/s/^          - \(vm-[a-z0-9-]*\)$/\1/p' .github/workflows/ci.yml | sort)
    local=$(tr ' ' '\n' <<< "{{ vm_tests }}" | sort)
    if [ "$ci" != "$local" ]; then
        echo "VM test lists differ (justfile vm_tests vs ci.yml matrix):"
        diff <(echo "$local") <(echo "$ci") || true
        rc=1
    fi
    exit $rc

nix-lint:
    #!/usr/bin/env bash
    set -euo pipefail
    mapfile -t files < <({{ files }} '*.nix')
    nixfmt --check "${files[@]}"
    deadnix --fail "${files[@]}"
    rc=0
    for f in "${files[@]}"; do statix check "$f" || rc=1; done
    if grep -lE '/nix/store/[0-9a-z]{32}-' "${files[@]}"; then
        echo "hard-coded store paths in the files above"; rc=1
    fi
    exit $rc

py-lint:
    {{ files }} '*.py' | xargs -r ruff format --check
    {{ files }} '*.py' | xargs -r ruff check

rs-lint:
    cargo fmt --manifest-path launcher/Cargo.toml --all -- --check
    cargo fmt --manifest-path launcher/fuzz/Cargo.toml --all -- --check
    cargo clippy --manifest-path launcher/Cargo.toml --all-targets --all-features -- -D warnings

# seccomp/src/flatpak-syscalls-private.h is a verbatim copy of Flatpak's.
c-lint:
    {{ files }} '*.c' '*.h' ':!seccomp/src/flatpak-syscalls-private.h' | xargs -r clang-format --dry-run --Werror

# Every shell script: *.sh and anything with a sh/bash shebang.
sh-lint:
    #!/usr/bin/env bash
    set -euo pipefail
    mapfile -t all < <({{ files }} ':!*.json')
    { {{ files }} '*.sh'
      for f in "${all[@]}"; do
        if [ -f "$f" ] && head -n 1 "$f" | grep -qE '^#!.*sh'; then echo "$f"; fi
      done; } | sort -u | xargs -r shellcheck -e SC1091

actions-lint:
    actionlint
    zizmor --offline .github

# The example profiles against the launcher's JSON schema.
json-lint:
    check-jsonschema --check-metaschema launcher/profile.schema.json
    check-jsonschema --schemafile launcher/profile.schema.json docs/examples/*.profile.json

# Lint, run the unit tests, then evaluate every output of the flake (no VM tests built).
check: lint unit
    nix flake check --no-build

# Unit tests that need neither a VM nor Flatpak.
unit: unit-launcher unit-lib unit-db unit-seccomp unit-migrate

unit-launcher:
    cargo test --manifest-path launcher/Cargo.toml
    cargo test --manifest-path launcher/Cargo.toml --features probe-hook

# flatnix-mkprofile's unit tests (ports of Flatpak's permission tests).
unit-lib:
    python3 -I -B lib/tests/test_mkprofile.py lib/mkprofile lib/tests/fixtures/db db/flathub-permissions.json

# flatnix-migrate (a fake home and store in a temporary directory).
unit-migrate:
    python3 -I -B migrate/tests/test_migrate.py migrate

# The scraper's GKeyFile handling and the GVariant decoder (fuzzed with
# Flathub's current summary.idx, which it downloads).
unit-db:
    python3 -I -B db/tests/test_units.py

# The seccomp generator's CLI and the filters' behaviour under bwrap (needs
# unprivileged user namespaces; on Ubuntu 24.04:
# sysctl kernel.apparmor_restrict_unprivileged_userns=0).
unit-seccomp:
    bash seccomp/tests/cli-and-nix.sh
    bash seccomp/tests/run.sh "$(nix build --no-link --print-out-paths .#packages.{{ system }}.seccomp-filters)"

# Fuzz the launcher's parsers: every target, or the ones named, for
# `seconds` each (launcher/fuzz/README.md; the weekly fuzz workflow).
fuzz seconds="60" *targets:
    nix develop .#fuzz --command launcher/fuzz/run.sh {{ seconds }} {{ targets }}

# The seccomp generator under ASan and UBSan, over every filter and the
# CLI's error paths (seccomp/sanitizers.nix; the weekly fuzz workflow).
seccomp-sanitizers:
    nix build -L .#checks.{{ system }}.seccomp-sanitizers

# Build the launcher, the seccomp filters, the Flathub database and the probe (no VM).
build:
    nix build -L .#packages.{{ system }}.{flatnix-run,flatnix-run-probe,seccomp-filters,flathub-db,probe}

# Run one VM test (see vm_tests above). Needs KVM.
test name="vm-basic":
    nix build -L .#checks.{{ system }}.{{ name }}

# Run every VM test. Needs KVM.
test-all:
    nix build -L {{ prepend(".#checks." + system + ".", vm_tests) }}

# Refresh db/*.json from Flathub, cross-checked against `flatpak remote-info`
# (a throwaway flatpak user installation; the real ones are not touched).
db-update *args="--validate":
    nix run .#flathub-db-update -- db {{ args }}

# Compare two probe reports (tests/probe/README.md); fails if the second
# sandbox is more permissive than the first, e.g.
# just probe-parity flatpak-org.example.App.json flatnix-org.example.App.json
probe-parity reference candidate:
    python3 -I tests/probe/compare.py --fail-on-more-permissive {{ reference }} {{ candidate }}
