# Contributing to flatnix

Bug reports, test results on hardware or desktops we have not tried, and
pull requests are welcome. For a security problem, follow
[`SECURITY.md`](SECURITY.md) instead of opening a public issue.

Before you change behaviour, read [`docs/architecture.md`](docs/architecture.md).
It is the binding design: the threat model (§1), what every component must
do, and the parity table with Flatpak (§7). A change that departs from
Flatpak needs a reason there.

## Development shell

Everything (the Rust, Python and C toolchains, every linter and formatter,
`just` and `pre-commit`) comes from the flake's dev shell:

```sh
nix develop        # or, with direnv: direnv allow
just               # lists the tasks
```

On first entry the shell installs the git hooks (`pre-commit`,
`commit-msg`, `pre-push`) and sets `.gitmessage` as the commit template.
The hooks call tools from the shell, so run `git commit` and `git push`
inside it (or with direnv active).

| task | what it does |
|---|---|
| `just fmt` | format Nix, Python, Rust and C in place |
| `just lint` | every linter, without rewriting (CI runs this) |
| `just unit` | launcher, mkprofile, database and seccomp unit tests (no VM) |
| `just check` | `lint`, `unit`, then `nix flake check --no-build` (`just flake-eval`) |
| `just check-changed` | the parts of `just check` that your changes need (the pre-push hook, below) |
| `just build` | the launcher, the seccomp filters, the database and the probe |
| `just test <name>` | one NixOS VM test, e.g. `just test vm-strict` (needs KVM) |
| `just test-group <group>` | one CI group of VM tests ([`tests/vm/ci-groups.json`](tests/vm/ci-groups.json)), as CI runs it (needs KVM) |
| `just test-all` | every VM test (needs KVM; slow) |
| `just fuzz [seconds] [targets]` | the launcher's parser fuzz targets ([`launcher/fuzz/README.md`](launcher/fuzz/README.md)) |
| `just seccomp-sanitizers` | the seccomp generator under ASan and UBSan |

The seccomp unit tests run bwrap and need unprivileged user namespaces (on
Ubuntu 24.04: `sysctl kernel.apparmor_restrict_unprivileged_userns=0`).

Flakes only see files git knows about. Before `nix build` or `nix flake
check` on a checkout with new files, `git add -N <file>` them.

## Git hooks

- **pre-commit**: file hygiene, detect-secrets, nixfmt, deadnix, statix, no
  hard-coded store paths, ruff, shellcheck, actionlint, zizmor, cargo fmt,
  clang-format, and the profile schema, over the staged files.
- **commit-msg**: the subject must be a Conventional Commit (below).
- **pre-push**: `just check-changed`: the parts of `just check` that the
  files you changed need (below). `FLATNIX_FULL_CHECK=1 git push` runs all
  of `just check`.

Do not bypass them with `--no-verify`; CI runs the same checks, plus the
builds and the VM tests.

### What the pre-push hook runs

[`scripts/check-changed`](scripts/check-changed) compares the working tree
(and the commits being pushed) with the merge base of `origin/development`
(else `origin/main`; `FLATNIX_CHECK_BASE=<ref>` picks another) and runs:

| changed | recipes |
|---|---|
| `launcher/` Rust, `Cargo.*`, `rustfmt.toml` | `rs-lint` (rustfmt, clippy), `unit-launcher` |
| `launcher/profile.schema.json`, `docs/examples/` | `json-lint`, `unit-launcher`, `unit-lib` |
| `lib/` | `unit-lib` |
| `db/` | `unit-db` |
| `seccomp/` | `unit-seccomp` |
| `migrate/` | `unit-migrate` |
| `*.py`, `ruff.toml` | `py-lint` |
| `*.c`, `*.h`, `.clang-format` | `c-lint` |
| `*.sh`, scripts with a shell shebang | `sh-lint` |
| `*.nix` | `nix-lint`, `flake-eval` |
| `.github/` | `actions-lint` (actionlint, zizmor) |
| `zypak/` | `flake-eval` (its patches are read at evaluation) |
| Markdown, licences, the probe's reference captures, dotfiles | nothing more |
| `flake.lock`, `nix/`, `justfile`, `.pre-commit-config.yaml`, `scripts/check-changed` | all of `just check` (they change the tools or the checks) |
| any other file, any file in a top-level directory without a rule (a new component), or no merge base | all of `just check` |

`hygiene` (file hygiene, and that every VM test is in one CI group) always
runs. A renamed file counts under its old path and its new one.

**Trade-off.** A push that only touches `docs/` takes seconds instead of the
10+ minutes of `just check`, and a launcher change no longer waits for the
database tests (which download Flathub's summary). What it gives up: a
change whose effect reaches beyond the rules above (say, a `lib/` change
that only a launcher test would notice) is caught by CI on the pull request
instead of before the push. CI always runs everything, and `ci-result`
gates every merge, so nothing unchecked reaches `development`. Run
`FLATNIX_FULL_CHECK=1 git push` (or `just check`) before pushing a change
that cuts across components.

## Branches

```
feature branch  ->  development  ->  main
```

- Branch off `development`. Name the branch after the change, with the
  commit type as prefix: `feat/electron`, `fix/probe-references`,
  `docs/roadmap-v2`, `test/gpu`.
- Open the pull request against `development`. CI runs on every pull
  request: lint, unit tests, builds for x86_64 and aarch64 against
  nixos-unstable and the current stable release, and every VM test (see
  [CI](#ci)).
- Merge with auto-merge, so the pull request merges by itself once
  `ci-result` is green: `gh pr merge --auto --merge <number>`. Merge
  commits are the only method the branch rules allow. Auto-merge waits for
  the required check, not for a review: request one first if you want it,
  and `gh pr merge --disable-auto <number>` takes it back.
- `development` is merged into `main` for a release. `main` is what users
  get from `github:WitteShadovv/flatnix`.
- Do not force-push shared branches (`development`, `main`).

## CI

[`.github/workflows/ci.yml`](.github/workflows/ci.yml); the one check the
branch rules require is `ci-result`, which is green only if every other job
is.

| job | what | waits for |
|---|---|---|
| `changes` | is this pull request documentation only? the VM test groups | - |
| `lint` | `just lint`, `just unit`, `nix flake check --no-build` | - |
| `build-x86_64` | what the VM tests use from the flake (`prebuild` in [`tests/vm/ci-groups.json`](tests/vm/ci-groups.json)), pushed to Cachix | `changes` |
| `vm-tests` | the VM tests, in 8 groups | `build-x86_64` |
| `checks-x86_64` | every other package and every check that is not a VM test | `build-x86_64` |
| `build-aarch64` | every package and every check that is not a VM test (aarch64 runners have no KVM) | `changes` |
| `ci-result` | requires all of the above | all |

Each of `build-*`, `checks-*` and `vm-tests` runs against nixos-unstable
(the lock file) and nixos-26.11. `changes` resolves the nixos-26.11 and
Home Manager release-26.11 commits once, and every job of the run builds
those, so a branch that moves during a run neither mixes revisions nor
makes the VM jobs rebuild what `build-x86_64` built.

The packages and checks are read from the flake, not listed by hand, so a
new check is built without a workflow change. `scripts/ci-build` skips only
the VM tests (in groups, below), the aliases of a VM test (`nixos-basic`,
which `just hygiene` checks is the same derivation as `vm-sandbox`), and
the checks under `elsewhere` in `tests/vm/ci-groups.json`:
`seccomp-sanitizers`, which the weekly fuzz workflow builds. If the flake's
packages or checks fail to evaluate, the job fails.

**VM test groups.** The 29 VM tests run in 8 groups per nixpkgs branch
instead of one job each: a group's tests share a runner's Nix install and
downloads, and 16 jobs fit GitHub's concurrent-job limit where 58 queued
for minutes. The groups are balanced by measured run time (vm-zypak, the
longest at about 5 minutes, runs alone); within a group up to `parallel`
tests run at once (2 for 2-core, 2 GB VMs on the 4-CPU, 16 GB runners; 1
where a test's VM takes 4 CPUs). Each test's log is its own section,
headed with its name and result; a failure is named in the job's
annotations and summary, and the other tests of the group still run. A new
VM test goes into one group of `tests/vm/ci-groups.json`: `just hygiene`
fails until every `checks.*.vm-*` is in exactly one. The trade-off: when a
test fails, re-running the failed job re-runs its group (a few minutes),
not only that test; run it alone with `just test <name>`.

**Why `build-x86_64` gates the VM tests.** Every VM test uses the
launcher, the seccomp filters, the database, the wrapper builder, zypak and
the probe. With a cold cache (any change to them) the 16 VM jobs would each
build them at the same time; built once and pushed to Cachix first, the VM
jobs download them. That costs the gate job's start-up (about half a
minute) on the critical path, and saves 15 duplicate builds and a failed
launcher build reaching 16 runners. The other checks (`checks-x86_64`) do
not gate the VM tests: they run next to them.

**Documentation-only pull requests.** When a pull request into
`development` or `main` changes only Markdown files at the top level or
under `docs/` (but not under `docs/examples/`, which the profile-schema
check and the launcher's tests read), CI runs only `changes` and `lint`
and skips the builds and VM tests; `ci-result` accepts
those skips and no other. The rule is in
[`scripts/ci-docs-only`](scripts/ci-docs-only). It holds because nothing
reads those files: `just hygiene` fails if a Nix path, an
`include_str!`/`include_bytes!` or a Rust or Python file read names a `.md`
file or a `docs/` path other than `docs/examples`. It fails closed: if the
list of changed files cannot be read, or is empty, everything runs. A
renamed file counts under its old path too, so moving code into `docs/`
is not documentation. Any other file under `docs/`, and Markdown in any
other directory (a README next to code, or in a directory added later),
runs everything. A pull
request into another branch (stacked on another pull request) always runs
everything: retargeting it starts no new run, and a docs-only green would
then vouch for the other branch's code. Pushes to `main`, the daily run,
manual runs and the database update's run (`workflow_call`) always run
everything.

All Nix builds in CI use `fallback = true`: a path the binary cache fails
to deliver (a Cachix timeout once failed whole runs) is built instead.

## Commit messages

[Conventional Commits](https://www.conventionalcommits.org/):

```
<type>(<scope>): <description>
```

- types: `feat fix docs style refactor perf test build ci chore revert`
- scopes (optional): `launcher lib modules seccomp db tests probe docs ci flake`
- the body says what changed and why, and which test shows it works.

`git commit` without `-m` opens the template (`.gitmessage`). Add a line to
the `[Unreleased]` section of [`CHANGELOG.md`](CHANGELOG.md) for a change a
user would notice.

## Tests

- A behaviour change in the launcher, the wrapper builder or the modules
  needs a test: a unit test where possible, a NixOS VM test
  ([`tests/vm/README.md`](tests/vm/README.md)) for anything that depends on
  a real session (D-Bus, portals, Wayland, signals).
- VM tests run headless in QEMU inside the Nix build sandbox and never touch
  your desktop session. Do not test sandbox behaviour against your own
  session or your own `~/.var/app`.
- A parser change (key files, profiles, finish-args, D-Bus messages, the
  shim's and Spawn's argv) should keep `just fuzz` quiet; a bug fuzzing
  finds gets a unit test next to the code it fixes
  ([`launcher/fuzz/README.md`](launcher/fuzz/README.md)).
- The differential probe ([`tests/probe/README.md`](tests/probe/README.md))
  compares a sandbox with real Flatpak. Its reference captures are scrubbed
  of personal and host-specific data; check a recapture's diff before you
  commit it.

## Code and licence

- Rust: `cargo fmt`, clippy with `-D warnings`, `cargo doc` without
  warnings (module docs as `//!`). Python: stdlib only in
  `lib/mkprofile` and `db/`, `ruff`. Nix: `nixfmt`, `deadnix`, `statix`.
  C: `clang-format`.
- flatnix is GPL-3.0-or-later. By contributing you agree that your
  contribution is licensed under GPL-3.0-or-later. Start every new source
  file with `SPDX-License-Identifier: GPL-3.0-or-later`; a file that
  cannot carry a header gets an entry in `REUSE.toml` (`reuse lint`, in
  `just hygiene`, checks both).
- Code ported from Flatpak (LGPL-2.1-or-later) keeps Flatpak's copyright
  notice and names the upstream file. Its header also says that it is
  derived from Flatpak and distributed under GPL-3.0-or-later as section 3
  of the LGPL-2.1 permits (copy the note from an existing ported file such
  as `launcher/src/run/exports.rs`).
  `seccomp/src/flatpak-syscalls-private.h` stays a verbatim upstream copy
  with its LGPL-2.1-or-later notice.
- No personal data in commits: no user names, home paths, host names or
  machine IDs in code, tests or captured references.
