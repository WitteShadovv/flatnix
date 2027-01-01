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

# Every VM test (checks.<system>.<name>; tests/vm/README.md), from the CI
# groups in tests/vm/ci-groups.json (`just hygiene` checks that each VM test
# is in exactly one, or under `ondemand`). nixos-basic is an alias of
# vm-sandbox and not repeated; the on-demand tests (vm-bench) are left out.
vm_tests := `jq -r '[.groups[].tests[]] | join(" ")' tests/vm/ci-groups.json`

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
# verbatim data), JSON and TOML syntax, shebang <-> executable bit. And
# `reuse lint`: every file has a copyright and licence (its header or
# REUSE.toml), and every licence has its text in LICENSES/. And every
# citation of the documentation in the code (`architecture.md 6.4`, or a
# title: `"D-Bus proxy" in docs/architecture.md`) names an existing heading.
# And the links between the files, and the changelog fragments. And no
# unexplained fixed sleep or wait_until_fails in a VM test script
# (scripts/check-vm-sleeps.py).
# And no launcher test that skips its checks without saying so
# (scripts/check-test-skips.py), and the self-test of CI's check of its
# skips against an allow-list (scripts/check-ci-skips.py). And probe
# references that are too old for VERSION (tests/probe/launcher_stamp.py).
hygiene:
    #!/usr/bin/env bash
    set -euo pipefail
    verbatim='^((lib/tests/fixtures/)?db/[^/]+\.json|tests/probe/reference/.*|LICENSE|LICENSES/.*|seccomp/COPYING\..*|flake\.lock|launcher/Cargo\.lock|launcher/fuzz/seeds/.*|db/tests/fixtures/.*)$'
    rc=0
    reuse lint --lines || rc=1
    python3 -I scripts/check-doc-citations.py --self-test || rc=1
    {{ files }} '*.nix' '*.rs' '*.py' ':!scripts/check-doc-citations.py' | xargs -r python3 -I scripts/check-doc-citations.py || rc=1
    # no fixed sleeps as synchronisation, and no wait_until_fails, in the VM
    # test scripts (scripts/check-vm-sleeps.py, tests/vm/README.md "Waits, not sleeps")
    python3 -I scripts/check-vm-sleeps.py --self-test || rc=1
    {{ files }} 'tests/vm/*.nix' 'tests/vm/helpers.py' 'tests/apps/vm.nix' | xargs -r python3 -I scripts/check-vm-sleeps.py || rc=1
    # no test that skips without a SKIPPED line (CONTRIBUTING.md, "Tests")
    python3 -I scripts/check-test-skips.py --self-test || rc=1
    {{ files }} 'launcher/*.rs' | xargs -r python3 -I scripts/check-test-skips.py || rc=1
    # the check of CI's unit-test step against its allow-list of skips
    python3 -I scripts/check-ci-skips.py --self-test || rc=1
    python3 -I tests/probe/launcher_stamp.py --check-age || rc=1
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
    # examples/README.md shows the demo VM's commands verbatim, in a sh block (the
    # vm-try VM test runs that file and checks the output it shows)
    python3 -I -c 'import sys; c = open(sys.argv[1]).read(); sys.exit(0 if "```sh\n" + c + "```\n" in open(sys.argv[2]).read() else sys.argv[2] + ": does not show " + sys.argv[1] + " verbatim in a sh block")' examples/demo-vm/commands.txt examples/README.md || rc=1
    # every VM test (checks.*.vm-*) is in exactly one CI group or under
    # `ondemand`, and the two name nothing else (tests/vm/ci-groups.json, tests/vm/README.md)
    groups=tests/vm/ci-groups.json
    vm=$(nix eval --json .#checks.x86_64-linux --apply builtins.attrNames | jq -r '.[] | select(startswith("vm-"))' | sort)
    # the on-demand VM tests (vm-bench) are in no group and run only when asked
    grouped=$(jq -r '.groups[].tests[], (.ondemand | keys[])' "$groups" | sort)
    if dup=$(uniq -d <<< "$grouped") && [ -n "$dup" ]; then
        echo "$groups: in more than one group, or in a group and ondemand:" $dup; rc=1
    fi
    if [ "$vm" != "$(sort -u <<< "$grouped")" ]; then
        echo "$groups: the groups differ from the VM tests (< tests/vm, > groups):"
        diff <(echo "$vm") <(sort -u <<< "$grouped") || true
        rc=1
    fi
    if dup=$(jq -r '.groups[].name' "$groups" | sort | uniq -d) && [ -n "$dup" ]; then
        echo "$groups: group names used twice:" $dup; rc=1
    fi
    if ! jq -e '[.groups[] | (.name | test("^[a-z0-9-]+$")) and (.parallel | type == "number" and . >= 1)] | all' "$groups" > /dev/null; then
        echo "$groups: every group needs a name of [a-z0-9-] and a parallel >= 1"; rc=1
    fi
    pkgs=$(nix eval --json .#packages.x86_64-linux --apply builtins.attrNames | jq -r '.[]')
    for p in $(jq -r '.prebuild[]' "$groups"); do
        grep -qxF "$p" <<< "$pkgs" || { echo "$groups: prebuild: no package $p"; rc=1; }
    done
    # scripts/ci-build skips the aliases and the checks built elsewhere: an
    # alias must be the very derivation of the VM test it names, and both
    # lists must name checks (not VM tests, which only the groups run)
    checks=$(nix eval --json .#checks.x86_64-linux --apply builtins.attrNames | jq -r '.[]')
    for c in $(jq -r '(.aliases | keys[]), (.elsewhere | keys[])' "$groups"); do
        grep -qxF "$c" <<< "$checks" || { echo "$groups: no check $c"; rc=1; }
        [[ $c != vm-* ]] || { echo "$groups: $c is a VM test: put it in a group"; rc=1; }
    done
    aliases=$(jq -c '.aliases' "$groups")
    same=$(nix eval --json .#checks.x86_64-linux --apply 'c: builtins.mapAttrs (a: t: (c.${a} or { }).drvPath or "" == (c.${t} or { }).drvPath or null) (builtins.fromJSON '"''$aliases''"')')
    for a in $(jq -r 'to_entries[] | select(.value != true) | .key' <<< "$same"); do
        echo "$groups: alias $a is not the same derivation as $(jq -r --arg a "$a" '.[$a]' <<< "$aliases")"; rc=1
    done
    # test systems take the flake's package set (tests/shared-pkgs.nix): a
    # nixosSystem with its own nixpkgs.hostPlatform (or system, localSystem,
    # ...) evaluates every package it uses again (CONTRIBUTING.md,
    # "Evaluation cost"). tests/fixtures/ holds users' configurations as
    # they are (the previous release's template, tests/eval/previous-release.nix
    # gives it the shared package set instead).
    if own=$({{ files }} 'tests/*.nix' ':!tests/fixtures/**' | xargs -r grep -nE 'nixpkgs\.(hostPlatform|buildPlatform|localSystem|crossSystem|system)([^A-Za-z]|$)|(hostPlatform|buildPlatform|localSystem|crossSystem) *=' | grep -vE '^[^:]+:[0-9]+:[[:space:]]*#') && [ -n "$own" ]; then
        echo "a test system with a nixpkgs of its own (use tests/shared-pkgs.nix):"
        echo "$own"; rc=1
    fi
    # a test that drops a listener and expects nobody to listen fails now and
    # then: a process that another test starts holds a copy for a moment
    if own=$({{ files }} 'launcher/*.rs' | xargs -r grep -nE 'drop\([A-Za-z_:]*UnixListener::bind') && [ -n "$own" ]; then
        echo "a dead socket made with drop() (use crate::test_dead_socket):"
        echo "$own"; rc=1
    fi
    # the same with a lock
    if own=$({{ files }} 'launcher/*.rs' | xargs -r grep -lPz 'assert(_eq)?!\(\s*unsafe \{ libc::flock\([^;{}]*LOCK_NB[^;{}]*\}\s*(,|==)\s*0') && [ -n "$own" ]; then
        echo "a test that expects a lock to be free at once (use crate::test_wait):"
        echo "$own"; rc=1
    fi
    # scripts/ci-docs-only lets a pull request that changes only Markdown
    # skip the builds and VM tests: nothing may read a .md file or anything
    # under docs/ but docs/examples (Nix paths, include_str!, file reads)
    readers=$({{ files }} '*.nix' | xargs -r grep -nE '(\.\.?/|")[^" ;]*(docs\b|\.md\b)' | grep -vE '^[^:]+:[0-9]+:[[:space:]]*#' || true
        {{ files }} '*.rs' | xargs -r grep -nE '(include_(str|bytes)!|read_to_string|fs::read|File::open)\([^)]*(docs/|\.md)' || true
        {{ files }} '*.py' | xargs -r grep -nE '(open|read_text|read_bytes|Path)\([^)]*(docs/|\.md)' || true)
    if readers=$(grep -v 'docs/examples' <<< "$readers") && [ -n "$readers" ]; then
        echo "documentation read by a build or test (scripts/ci-docs-only would skip it):"
        echo "$readers"; rc=1
    fi
    # relative links and their anchors, repository paths with an anchor and
    # the section numbers cited from docs/security-tradeoffs.md resolve
    # (scripts/check-md-links.py); changelog.d/ holds only well-formed
    # fragments (scripts/changelog.py, CONTRIBUTING.md "Changelog"); every
    # copy of the project version matches VERSION (scripts/version.py,
    # docs/releasing.md 1.1)
    python3 -I scripts/check-md-links.py || rc=1
    python3 -I scripts/changelog.py check || rc=1
    python3 -I scripts/version.py check || rc=1
    # docs/app-matrix-results.md names every verdict tests/apps/expected.json
    # changed since the run it records (scripts/check-matrix-results.py)
    python3 -I scripts/check-matrix-results.py --self-test || rc=1
    python3 -I scripts/check-matrix-results.py || rc=1
    # docs/tested-apps.md is what tests/apps/expected.json renders
    # (scripts/app-matrix tested-apps, tests/apps/appmatrix/testedapps.py)
    python3 -I scripts/app-matrix tested-apps --check || rc=1
    # every file under the core's directories is listed in
    # docs/security-core.md as core or outside it, and the sizes the page
    # gives are roughly the measured ones (scripts/security-core.py)
    python3 -I scripts/security-core.py --self-test || rc=1
    python3 -I scripts/security-core.py --check docs/security-core.md > /dev/null || rc=1
    exit $rc

# The security-critical core (docs/security-core.md): each file with its
# lines of code, per area and in total. `just hygiene` checks the list.
security-core:
    python3 -I scripts/security-core.py docs/security-core.md

# What flatnix-run would launch, compared with the build of BASE (a git
# ref) for a set of profiles: the dry-run bwrap and proxy argv, the
# environment, --show-permissions, --file-access and refusals must be the
# same byte for byte (scripts/compare-bwrap-args.py). For refactors that
# must not change a sandbox, such as shrinking the core
# (docs/security-core.md 6). Builds both in a throwaway directory.
compare-bwrap-args base="origin/development":
    #!/usr/bin/env bash
    set -euo pipefail
    export FLATNIX_TEST_SECCOMP_FILTERS="${FLATNIX_TEST_SECCOMP_FILTERS:-$(nix build --no-link --print-out-paths .#packages.{{ system }}.seccomp-filters)}"
    tmp=$(mktemp -d)
    trap 'git worktree remove --force "$tmp/base" 2>/dev/null; rm -rf "$tmp"' EXIT
    git worktree add --quiet --detach "$tmp/base" "{{ base }}"
    cargo build --quiet --manifest-path "$tmp/base/launcher/Cargo.toml" --bin flatnix-run --target-dir "$tmp/old"
    cargo build --quiet --manifest-path launcher/Cargo.toml --bin flatnix-run --target-dir "$tmp/new"
    python3 -I scripts/compare-bwrap-args.py "$tmp/old/debug/flatnix-run" "$tmp/new/debug/flatnix-run"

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

# Every Python file: *.py and anything with a python shebang (scripts/bench).
# scripts/lint-regex-anchors.py: no `^...$` validators (`$` also matches
# before a trailing newline); the test tooling under tests/ is exempt.
py-lint:
    #!/usr/bin/env bash
    set -euo pipefail
    mapfile -t all < <({{ files }} ':!*.json')
    mapfile -t py < <({ {{ files }} '*.py'
      for f in "${all[@]}"; do
        if [ -f "$f" ] && head -n 1 "$f" | grep -qE '^#!.*python'; then echo "$f"; fi
      done; } | sort -u)
    [ "${#py[@]}" -gt 0 ] || exit 0
    ruff format --check "${py[@]}"
    ruff check "${py[@]}"
    mapfile -t own < <(printf '%s\n' "${py[@]}" | grep -v '^tests/' || true)
    [ "${#own[@]}" -eq 0 ] || python3 -I scripts/lint-regex-anchors.py "${own[@]}"

# The fuzz crate (launcher/fuzz) gets clippy with every target, the GLib
# differentials included (glib and pkg-config come with the dev shell).
# rustdoc: the private items too, and its warnings (broken links, stray
# HTML) are errors.
rs-lint:
    cargo fmt --manifest-path launcher/Cargo.toml --all -- --check
    cargo fmt --manifest-path launcher/fuzz/Cargo.toml --all -- --check
    cargo clippy --manifest-path launcher/Cargo.toml --all-targets --all-features -- -D warnings
    cargo clippy --manifest-path launcher/fuzz/Cargo.toml --all-targets --features glib -- -D warnings
    RUSTDOCFLAGS='-D warnings' cargo doc --manifest-path launcher/Cargo.toml --no-deps --document-private-items --all-features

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
    check-jsonschema --check-metaschema launcher/profile.schema.json tests/apps/*.schema.json
    check-jsonschema --schemafile launcher/profile.schema.json docs/examples/*.profile.json
    for s in popular apps plan result; do check-jsonschema --schemafile tests/apps/$s.schema.json tests/apps/testdata/examples/$s.json; done
    check-jsonschema --schemafile tests/apps/popular.schema.json tests/apps/popular.json
    check-jsonschema --schemafile tests/apps/apps.schema.json tests/apps/apps.json
    check-jsonschema --schemafile tests/apps/expected.schema.json tests/apps/expected.json
    scripts/app-matrix plan --check

# e.g. `just changelog --dry-run` (prints the result, changes nothing).
# Before a release: fold the changelog fragments (changelog.d/) into the [Unreleased] section of CHANGELOG.md and delete them.
changelog *args:
    python3 -I scripts/changelog.py assemble {{ args }}

# e.g. `just version 0.2.0`. Before a release: set the project version in VERSION and in every copy of it (scripts/version.py, docs/releasing.md 2).
version new:
    python3 -I scripts/version.py set {{ new }}

# e.g. `just release-notes 0.2.0`. Print the version's section of CHANGELOG.md as its GitHub release notes, with links to the files at the tag (docs/releasing.md 2).
release-notes version:
    python3 -I scripts/changelog.py notes {{ version }}

# Build one wrapper again and compare it with the first build (`--inputs`:
# its flatnix inputs too; docs/releasing.md, "Reproducibility").
reproducible *args:
    scripts/check-reproducible {{ args }}

# Lint, run the unit tests, then evaluate every output of the flake (no VM tests built).
check: lint unit flake-eval-all

# The pre-push hook: scripts/check-changed picks the recipes from the files
# changed since the merge base with origin/development (FLATNIX_FULL_CHECK=1:
# all of `check`).
# The parts of `check` that the changed files need.
check-changed:
    scripts/check-changed

# Every output of the flake but the VM tests evaluates (nothing is built):
# a quicker look than flake-eval-all.
flake-eval:
    scripts/flake-eval

# Every output of the flake evaluates, the VM tests too (nothing is built),
# in a few smaller processes instead of one `nix flake check --no-build`
# (CONTRIBUTING.md, "Evaluation cost"). `check`, the pre-push hook and CI
# run this.
flake-eval-all:
    scripts/flake-eval --all

# Unit tests that need neither a VM nor Flatpak.
unit: unit-launcher unit-lib unit-db unit-seccomp unit-migrate unit-apps unit-bench unit-vmtools unit-scripts

# The link checker, the changelog fragment tool, the version tool, the
# permissions-diff GitHub Action, the security-core list's checker and
# the dry-run comparison (scripts/tests).
unit-scripts:
    python3 -I -B scripts/pyunit.py scripts/tests/test_doc_tools.py
    python3 -I -B scripts/pyunit.py scripts/tests/test_version.py
    cargo build --quiet --manifest-path launcher/Cargo.toml --bin flatnix-permissions-diff
    FLATNIX_PERMISSIONS_DIFF={{ justfile_directory() }}/launcher/target/debug/flatnix-permissions-diff python3 -I -B scripts/pyunit.py scripts/tests/test_permissions_diff_action.py
    python3 -I -B scripts/pyunit.py scripts/tests/test_security_core.py
    python3 -I -B scripts/pyunit.py scripts/tests/test_compare_bwrap_args.py
    python3 -I -B scripts/pyunit.py scripts/tests/test_ci_build.py
    python3 -I -B scripts/pyunit.py scripts/tests/test_check_changed.py

# The launcher's tests (the dry-run launches of
# launcher/tests/run_refusals_cli.rs need real seccomp filters), and the fuzz
# targets' properties over their committed seeds and the GLib differentials
# (launcher/fuzz/tests/replay.rs).
unit-launcher:
    #!/usr/bin/env bash
    set -euo pipefail
    export FLATNIX_TEST_SECCOMP_FILTERS="${FLATNIX_TEST_SECCOMP_FILTERS:-$(nix build --no-link --print-out-paths .#packages.{{ system }}.seccomp-filters)}"
    # Not below /tmp, as in CI: the sandbox has a /tmp of its own, and what a
    # test finds there can hide a mistake.
    TMPDIR=$(mktemp -d /var/tmp/flatnix-unit.XXXXXX)
    export TMPDIR
    trap 'rm -rf "$TMPDIR"' EXIT
    cargo test --manifest-path launcher/Cargo.toml
    cargo test --manifest-path launcher/Cargo.toml --features probe-hook
    cargo test --manifest-path launcher/fuzz/Cargo.toml --features glib --test replay

# flatnix-mkprofile's unit tests (ports of Flatpak's permission tests), and
# its path character check against libglib (PyGObject).
unit-lib:
    python3 -I -B scripts/pyunit.py lib/tests/test_mkprofile.py lib/mkprofile lib/tests/fixtures/db db/flathub-permissions.json
    python3 -I -B scripts/pyunit.py lib/tests/test_pathchars.py lib/mkprofile --require-glib
    FLATNIX_REQUIRE_GLIB=1 python3 -I -B scripts/pyunit.py lib/tests/test_builder_negatives.py lib/mkprofile tests/fixtures/flatpak-vectors.json
    python3 -I -B scripts/pyunit.py lib/tests/test_build_check.py lib/buildcheck lib/mkprofile lib/data lib/tests/fixtures/db

# The app matrix's planner, parsers, verdicts and comparison, on recorded
# inputs (tests/apps/README.md; no network, no Nix, no VM).
unit-apps:
    python3 -I -B scripts/pyunit.py tests/apps/test_appmatrix.py

# vm-bench's parser of the launcher's debug output (vm-bench itself runs
# only on demand; tests/vm/README.md).
unit-bench:
    python3 -I -B scripts/pyunit.py tests/vm/test_benchprobe.py

# The VM tests' time limit for one launch (tests/vm/bounded.py) and their
# shell conditions for "gone" (tests/vm/helpers.py); no VM.
unit-vmtools:
    python3 -I -B scripts/pyunit.py tests/vm/test_bounded.py
    python3 -I -B scripts/pyunit.py tests/vm/test_waits.py

# flatnix-migrate (a fake home and store in a temporary directory).
unit-migrate:
    python3 -I -B scripts/pyunit.py migrate/tests/test_migrate.py migrate

# The scraper's GKeyFile handling and the GVariant decoder, against GLib
# (PyGObject), offline: generated metadata and the fixtures in db/tests;
# the alias checker (offline, with fixtures); the summary signature check,
# the change set and update.sh --validate (offline; needs GnuPG).
unit-db:
    python3 -I -B scripts/pyunit.py db/tests/test_units.py --require-glib
    python3 -I -B scripts/pyunit.py db/tests/test_check_aliases.py
    python3 -I -B scripts/pyunit.py db/tests/test_provenance.py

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

# e.g. `just test-group session`; NIXPKGS_BRANCH=26.11 for the stable release.
# Run one CI group of VM tests (tests/vm/ci-groups.json) as CI does. Needs KVM.
test-group name:
    scripts/ci-vm-group {{ name }}

# e.g. `just ci-vm vm-spawn` or `just ci-vm session my-branch`; NIXPKGS_BRANCH=26.11 for the stable release.
# Run one VM test or CI group on GitHub Actions, on a pushed branch (default: the current one); prints the run's URL. No KVM needed; needs gh.
ci-vm target branch="":
    scripts/ci-vm-dispatch {{ quote(target) }} {{ quote(branch) }}

# What flatnix costs (docs/performance.md): evaluation, builds and closure
# of scripts/bench-desktop.nix, launch latency and memory in the vm-bench
# VM test (needs KVM). Starts no app on the host. E.g.
# `just bench --only eval,build --out /tmp/bench`; FLATNIX_VM_LOCK=<file>
# runs the VM test under flock.
bench *args:
    scripts/bench {{ args }}

# The demo output in docs/media (docs/troubleshooting.md): a report.txt excerpt and
# `flatnix-run --show-permissions` output. Starts no app.
media:
    scripts/media

# The README's demo in docs/media (demo.gif, demo.png, demo.txt) from the
# vm-demo VM test (needs KVM). Starts no app on the host. FLATNIX_VM_LOCK=<file>
# runs the VM test under flock.
demo:
    scripts/media-demo

# Refresh db/*.json from Flathub, cross-checked against `flatpak remote-info`
# (a throwaway flatpak user installation; the real ones are not touched).
db-update *args="--validate":
    nix run .#flathub-db-update -- db {{ args }}

# Check lib/data/aliases.json against Flathub and nixpkgs (db/README.md),
# e.g. `just check-aliases --offline` or `just check-aliases --nixpkgs nixos-26.11`.
check-aliases *args:
    nix run .#check-aliases -- {{ args }}

# Compare two probe reports (tests/probe/README.md); fails if the second
# sandbox is more permissive than the first, e.g.
# just probe-parity flatpak-org.example.App.json flatnix-org.example.App.json
probe-parity reference candidate:
    python3 -I tests/probe/compare.py --fail-on-more-permissive {{ reference }} {{ candidate }}

# The app matrix (docs/app-matrix.md) for the apps named (Flathub IDs or
# nixpkgs attributes), each in the VM of vm-app-matrix; then the report in
# the same folder. Keep it to a few apps: the whole matrix runs in CI.
# Needs KVM. FLATNIX_VM_LOCK: a lock file shared with other VM runs.
app-test +apps:
    out=app-matrix-out/$(date +%Y%m%d-%H%M%S) && \
    scripts/app-matrix run --apps "{{ apps }}" --out "$out" --vm-lock "${FLATNIX_VM_LOCK:-}" \
        --min-free-gib 4 --max-jobs 2 && \
    scripts/app-matrix report --results "$out" --plan "$out/plan.json" --out "$out/report" \
        --fail-on never --summary /dev/null

# Every app of the matrix, shard after shard (hours on a laptop; CI runs it
# weekly, .github/workflows/app-matrix.yml).
app-matrix shards="8":
    out=app-matrix-out/$(date +%Y%m%d-%H%M%S) && \
    scripts/app-matrix plan --shards {{ shards }} --out "$out/plan.json" && \
    for k in $(seq {{ shards }}); do \
        scripts/app-matrix run --plan "$out/plan.json" --shard "$k" --out "$out/shard-$k" \
            --vm-lock "${FLATNIX_VM_LOCK:-}" --min-free-gib 4 --max-jobs 2 --budget-min 600; \
    done && \
    scripts/app-matrix report --results "$out" --plan "$out/plan.json" --out "$out/report" \
        --fail-on never --summary /dev/null

# docs/tested-apps.md, the app matrix's verdicts in plain words, from
# tests/apps/expected.json, popular.json and apps.json. `just hygiene`
# fails when the page is out of date.
tested-apps:
    python3 -I scripts/app-matrix tested-apps

# How confined the matrix's apps are (docs/confinement.md): builds each
# app's wrapper under both strictness settings and a report with only those
# apps, counts what the profiles grant and rewrites the generated part of
# docs/confinement.md. No app starts and no VM boots, but every app's
# closure is realised (tens of GiB; a remote builder helps).
confinement *args:
    scripts/app-matrix confinement --out confinement-out --doc docs/confinement.md {{ args }}

# Refresh tests/apps/popular.json from Flathub and propose rows for new apps
# in tests/apps/apps.json (review them before committing).
app-matrix-update count="1000":
    scripts/app-matrix update --count {{ count }}
