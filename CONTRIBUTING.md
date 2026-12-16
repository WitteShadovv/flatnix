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
| `just check` | `lint`, `unit`, then `nix flake check --no-build` |
| `just build` | the launcher, the seccomp filters, the database and the probe |
| `just test <name>` | one NixOS VM test, e.g. `just test vm-strict` (needs KVM) |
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
- **pre-push**: `cargo clippy -D warnings` and `just check`.

Do not bypass them with `--no-verify`; CI runs the same checks, plus the
builds and the VM tests.

## Branches

```
feature branch  ->  development  ->  main
```

- Branch off `development`. Name the branch after the change, with the
  commit type as prefix: `feat/electron`, `fix/probe-references`,
  `docs/roadmap-v2`, `test/gpu`.
- Open the pull request against `development`. CI runs on every pull
  request: lint, unit tests, builds for x86_64 and aarch64 against
  nixos-unstable and the current stable release, and every VM test.
- `development` is merged into `main` for a release. `main` is what users
  get from `github:WitteShadovv/flatnix`.
- Do not force-push shared branches (`development`, `main`).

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

- Rust: `cargo fmt`, clippy with `-D warnings`. Python: stdlib only in
  `lib/mkprofile` and `db/`, `ruff`. Nix: `nixfmt`, `deadnix`, `statix`.
  C: `clang-format`.
- flatnix is GPL-3.0-or-later. By contributing you agree that your
  contribution is licensed under GPL-3.0-or-later. Start every new source
  file with `SPDX-License-Identifier: GPL-3.0-or-later`.
- Code ported from Flatpak (LGPL-2.1-or-later) keeps Flatpak's copyright
  notice and names the upstream file. Its header also says that it is
  derived from Flatpak and distributed under GPL-3.0-or-later as section 3
  of the LGPL-2.1 permits (copy the note from an existing ported file such
  as `launcher/src/run/exports.rs`).
  `seccomp/src/flatpak-syscalls-private.h` stays a verbatim upstream copy
  with its LGPL-2.1-or-later notice.
- No personal data in commits: no user names, home paths, host names or
  machine IDs in code, tests or captured references.
