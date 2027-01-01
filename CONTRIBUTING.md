# Contributing to flatnix

Bug reports, pull requests and reports of how flatnix runs on your desktop are
welcome. To report a security problem, follow
[`SECURITY.md`](SECURITY.md) instead of opening a public issue.

Before you change behaviour, read [`docs/architecture.md`](docs/architecture.md).
It describes the threat model (§1), what each component must do, and the
parity table with Flatpak (§7). The code follows it: if the two disagree,
that is a bug. A change that departs from Flatpak needs a reason in that
document.

## Development shell

The flake's dev shell provides everything: the Rust, Python and C
toolchains, every linter and formatter, `just` and `pre-commit`.

```sh
nix develop        # or, with direnv: direnv allow
just               # lists the tasks
```

On first entry the shell installs the git hooks (`pre-commit`,
`commit-msg`, `pre-push`) and sets `.gitmessage` as the commit template.
The hooks call tools from the shell, so run `git commit` and `git push`
inside it, or with direnv active.

| Task | What it does |
|---|---|
| `just fmt` | format Nix, Python, Rust and C in place |
| `just lint` | run every linter without rewriting files (CI runs this) |
| `just unit` | launcher, wrapper builder, database, seccomp, `flatnix-migrate` and app matrix unit tests (no VM) |
| `just check` | `lint`, `unit`, then `just flake-eval-all`: every output of the flake evaluates, the VM tests too ([Evaluation cost](#evaluation-cost)) |
| `just flake-eval` | every output but the VM tests evaluates: a quicker look |
| `just check-changed` | the parts of `just check` that your changes need (the pre-push hook) |
| `just build` | build the launcher, the seccomp filters, the Flathub database and the probe |
| `just reproducible` | build one wrapper a second time and fail if it differs (`--inputs`: its flatnix inputs too, [docs/releasing.md](docs/releasing.md#6-reproducibility)) |
| `just test <name>` | one VM test, for example `just test vm-strict` (needs KVM) |
| `just test-group <group>` | one CI group of VM tests from [`tests/vm/ci-groups.json`](tests/vm/ci-groups.json), as CI runs it (needs KVM) |
| `just test-all` | every VM test (needs KVM, slow) |
| `just ci-vm <test-or-group> [branch]` | one VM test or CI group on GitHub Actions, on a pushed branch. Prints the run's URL (no KVM needed, [Running a VM test on GitHub](#running-a-vm-test-on-github)) |
| `just fuzz [seconds] [targets]` | the launcher's parser fuzz targets ([`launcher/fuzz/README.md`](launcher/fuzz/README.md)) |
| `just seccomp-sanitizers` | the seccomp generator under ASan and UBSan |
| `just db-update` | refresh the Flathub database ([`db/README.md`](db/README.md)) |

The seccomp unit tests run `bwrap` and need unprivileged user namespaces.
On Ubuntu 24.04, enable them with
`sysctl kernel.apparmor_restrict_unprivileged_userns=0`.

Flakes only see files that git tracks. Before `nix build` or `nix flake
check` on a checkout with new files, run `git add -N <file>`.

Without the dev shell, the plain Nix commands are:

```sh
nix flake check                      # everything, VM tests included (x86_64; needs KVM and ~12 GiB to evaluate)
nix flake check --option allow-import-from-derivation false   # also proves evaluation needs no IFD
nix build .#checks.x86_64-linux.vm-sandbox -L                 # one check
nix fmt                              # nixfmt
```

## Git hooks

| Hook | What it runs |
|---|---|
| pre-commit | over the staged files: file hygiene, detect-secrets, nixfmt, deadnix, statix, a check for hard-coded store paths, ruff, shellcheck, actionlint, zizmor, cargo fmt, clang-format, and the profile schema |
| commit-msg | checks that the subject is a Conventional Commit ([Commit messages](#commit-messages)) |
| pre-push | `just check-changed`: the parts of `just check` that the changed files need. `FLATNIX_FULL_CHECK=1 git push` runs all of `just check`. `FLAKE_CHECK_NIX` runs its evaluation on another machine ([Evaluating on another machine](#evaluating-on-another-machine)) |

Do not bypass the hooks with `--no-verify`. CI runs the same checks, plus
the builds and the VM tests.

### What the pre-push hook runs

[`scripts/check-changed`](scripts/check-changed) compares the working tree,
and the commits being pushed, with the merge base of `origin/development`.
If that branch does not exist it uses `origin/main`, and
`FLATNIX_CHECK_BASE=<ref>` picks another base. It then runs:

| Changed | Recipes |
|---|---|
| `launcher/` Rust, `Cargo.*`, `rustfmt.toml` | `rs-lint` (rustfmt, clippy), `unit-launcher` |
| `launcher/profile.schema.json`, `docs/examples/` | `json-lint`, `unit-launcher`, `unit-lib`, `flake-eval-all` |
| `lib/` | `unit-lib` |
| `lib/data/*.json` | `flake-eval-all` (Nix reads them), and `unit-launcher` for the two files that the launcher embeds |
| `db/` | `unit-db` |
| `seccomp/` | `unit-seccomp` |
| `migrate/` | `unit-migrate` |
| `tests/apps/` | `unit-apps`, `json-lint` |
| `scripts/changelog.py`, `scripts/check-md-links.py`, `scripts/security-core.py`, `scripts/version.py`, `scripts/tests/` | `unit-scripts` |
| `*.py`, `ruff.toml` | `py-lint` |
| `*.c`, `*.h`, `.clang-format` | `c-lint` |
| `*.sh`, scripts with a shell shebang | `sh-lint` |
| `*.nix` | `nix-lint`, `flake-eval-all` |
| `.github/` | `actions-lint` (actionlint, zizmor) |
| `zypak/` | `flake-eval-all` (its patches are read at evaluation) |
| `scripts/flake-eval` | `sh-lint`, `flake-eval-all` |
| Markdown (`changelog.d/` too), licences, the probe's reference captures, dotfiles | nothing more |
| `flake.lock`, `nix/`, `justfile`, `.pre-commit-config.yaml`, `scripts/check-changed` | all of `just check`, because they change the tools or the checks |
| any other file, a file in a top-level directory without a rule (a new component), or no merge base | all of `just check` |

`hygiene` always runs: file hygiene, the links between the files, the changelog
fragments and a check that every VM test is in exactly one CI group. It also
checks that [docs/security-core.md](docs/security-core.md) lists every file
under `launcher/src/`, `lib/`, `modules/`, `seccomp/` and `db/`, as part of the
security-critical core or outside it. Tests and Markdown files are left out. A
renamed file counts under both its old and its new path.

This is a trade-off. A push that only touches `docs/` takes seconds instead of
the 10 minutes or more of `just check`. A launcher change does not wait for the
database tests, which download Flathub's summary. In return, a change whose
effect reaches beyond the rules above is caught by CI on the pull request
instead of before the push. An example is a `lib/` change that only a launcher
test would notice. CI always runs everything, and `ci-result` gates every
merge, so nothing unchecked reaches `development`. Before pushing a change that
cuts across components, run `FLATNIX_FULL_CHECK=1 git push` or `just check`.

## Checks

`nix flake check` runs these. [`tests/vm/README.md`](tests/vm/README.md)
lists the VM tests and says how to run them.

| Check | What it covers |
|---|---|
| `launcher`, `spawn-units`, `launcher-probe` | the Rust launcher with `cargo test`. `spawn-units` is the same build, named for the Spawn tests. `launcher-probe` is the launcher built with the probe hook |
| `portal-interfaces` | the launcher's fixed portal allow-list has every portal interface of nixpkgs' xdg-desktop-portal but DynamicLauncher |
| `seccomp-filters`, `seccomp-behaviour` | the 48 filters (16 Flatpak variants, plus 16 with the flatnix-only `userns` flag and 16 with `nsnomount`), each exercised under `bwrap`. On x86_64 the multiarch ones also through the i386 ABI |
| `seccomp-golden` | the 16 Flatpak variants keep their recorded sha256, per libseccomp version (`seccomp/tests/golden-x86_64.json`, whose `_provenance` says which entries were compared with Flatpak's BPF, x86_64 only) |
| `seccomp-flatpak-parity` | the 16 Flatpak variants are byte-identical to what nixpkgs' `flatpak run` hands to `bwrap`, with the same libseccomp (x86_64 and aarch64, [seccomp/README.md](seccomp/README.md#comparison-with-flatpak)) |
| `proxy-parity`, `proxy-flatpak-oracle` | the launcher's xdg-dbus-proxy rules for every app of the Flathub database are Flatpak's but for the documented differences. The real proxy answers a sample of apps alike (`tests/proxy_parity.py`). The Flatpak side of that comparison gives the rules that nixpkgs' `flatpak run` gives for the same metadata (`tests/proxy_oracle.py`) |
| `seccomp-sanitizers` | the generator under ASan and UBSan, for every filter and its error paths (weekly, `.github/workflows/fuzz.yml`) |
| `flathub-db`, `db-units`, `db-consistency` | the Flathub database package,
the parser unit tests and cross-file consistency (alias and index targets
exist) |
| `profile-schema` | the example profiles validate against `launcher/profile.schema.json` |
| `eval-versions` | every package (the launcher, `flatnix-mkprofile`, `flatnix-migrate`, `flatnix-seccomp-gen`) and the launcher's `Cargo.toml` have the version in `VERSION` ([releasing.md 1.1](docs/releasing.md#11-version-numbers)) |
| `mkprofile`, `lib-tests` | the wrapper builder and its test suite: real wrappers of several apps, every profile accepted by `flatnix-run --check-profile` |
| `context-parity` | the builder's (Python) and the launcher's (Rust) ports of Flatpak's permission parser agree with each other and with `flatpak override` in a temporary home. The input is every Flathub app's finish-args, `tests/fixtures/flatpak-vectors.json` and a mutated corpus. Only flatnix's documented refusals differ |
| `override-precedence` | with `apps.<app ID>` and `apps.<pname>` both set, the pname-keyed value reaches the profile (`options.x11`, `options.spawn`) |
| `flatnix-migrate`, `app-index` | `flatnix-migrate` and the app index it reads |
| `eval-nixos`, `eval-nixos-disabled`, `eval-home-manager-stub`, `eval-broad-grants`, `eval-narrowing`, `eval-host-x11-tcp`, `eval-graphics-32bit`, `eval-host-userns`, `eval-landlock-kernel`, `eval-fhs-disabled` | module evaluation. With `enable = false` the system is unchanged. The `warnBroadGrants` warning. The default `strictness` leaves every wrapper's spec unchanged and the option reaches it. `fhs.enable = false` names the FHS packages it leaves unsandboxed. The warning for sshd `X11Forwarding` and Xorg `-listen tcp` that stays on, and none for `enableTCP` alone or an ssh client. A host without unprivileged user namespaces is refused. With `hardware.graphics.enable32Bit` the 32-bit driver root is in `/etc/flatnix/host.json` (x86_64 only). A 6.12 or later kernel whose last `lsm=` lacks `landlock` warns, also for CLI sandboxes only and for a quoted list. An older one sets the report's kernel line instead. None of it for `landlock = "off"` everywhere or without a kernel of its own |
| `activation-commands` | every command in flatnix's Home Manager and NixOS activation snippets is a bash builtin, a function, a store path or on the activation PATH that the pinned Home Manager and nixpkgs set ([`tests/activation-commands.py`](tests/activation-commands.py)). The scanner refuses the bare `systemctl` the shim's check once used |
| `eval-ignored-config`, `eval-home-manager-shadowed-apps` | the warnings about configuration files a sandboxed app does not read (`warnIgnoredConfig`) and about NixOS `apps` settings a Home Manager entry drops |
| `eval-only-listed` | `onlyListedApps`: in NixOS and Home Manager only the listed app changes compared with the same system without flatnix. A listed app that would run unsandboxed gives a warning, the other packages none |
| `eval-app-id-programs` | a `programs.<name>` option's own build next to the plain package in a list (NixOS `programs.firefox`, Home Manager `programs.chromium`) fails the evaluation. The error names both builds' store paths and the option to change. One build in both places does not |
| `eval-home-manager-nixos`, `eval-home-manager-standalone`, `home-manager-standalone` | the real Home Manager: as a NixOS module (`useUserPackages`) each package is wrapped on its own and `home-manager-path` passes the NixOS hook untouched. A standalone configuration evaluates without warnings and its `activationPackage` builds |
| `eval-spawn-modes`, `eval-spawn-portal-version`, `eval-flatpak-shim`, `eval-cli`, `eval-chromium-sandbox`, `eval-allow-userns`, `eval-desktop-components`, `eval-finish-arg-type` | evaluation of the Spawn modes and the required flatpak-portal version, the `flatpak` shim, CLI sandboxes, the Chromium sandbox defaults, `allowUserNamespaces` and `desktopComponents`. Also the type check of `apps.<name>.permissions` |
| `spawn-host-portal-check`, `spawn-portal-conflict`, `spawn-report`, `report-user-home-grants`, `report-home-manager-nixos`, `doctor-reads-report`, `report-runtime-overrides`, `report-stock-system`, `flatpak-shim-report`, `flatpak-shim-index` | built checks of the report, `flatnix doctor` on real reports, the Spawn portal set-up and the shim's app index |
| `eval-programs-modules`, `eval-home-manager-firefox`, `eval-library-without-module`, `template-default`, `template-home-manager`, `examples` | `programs.firefox` and `programs.thunderbird` (NixOS) and `programs.firefox` (Home Manager) put flatnix wrappers into the package lists. A `flatnix.lib.wrapPackage` wrapper without the module. The flake templates evaluate. Every file under `examples/` evaluates without warnings, with the apps it names handed to the wrapper builder (`tests/eval/examples.nix`, nothing is built) |
| `eval-previous-release` | the previous release's flake template (`tests/fixtures/previous-release`) evaluates against this flatnix without warnings. Two packages with one app ID fail with the one-package-per-app-ID message only ([releasing.md 2](docs/releasing.md#2-cutting-a-release)) |
| `consumer` | a minimal NixOS system that uses the module builds |
| `vm-*` (alias `nixos-basic` for `vm-sandbox`) | VM tests: real launches under a headless compositor, the probe inside the sandbox, the invariants of `docs/architecture.md` §1 ([`tests/vm/README.md`](tests/vm/README.md)) |
| `options-doc`, `probe` | the rendered option documentation and the static
probe |
| `eval-deprecated-options`, `reproducible-wrapper` | every renamed, deprecated and removed option still evaluates with its warning, or fails with its message ([Deprecating options](#deprecating-options)). The
second is a wrapper that `scripts/check-reproducible` builds twice and
compares ([docs/releasing.md](docs/releasing.md#6-reproducibility)) |

The comment above each check in `tests/flake-checks.nix`,
`tests/home-manager.nix` and `tests/vm/default.nix` says exactly what it
asserts.

The Home Manager checks need the flake input `home-manager`. Only `checks`
uses it. The modules, packages and library do not. Flake inputs are
fetched when first accessed, so a configuration that uses flatnix never
downloads it.

## Evaluation cost

`nix flake check --no-build` evaluates every package and every check in one
process. Nix keeps what it has evaluated in memory until the process ends,
about 11 GiB for this flake. Most of it comes from the `eval-*` checks, which
build many small NixOS systems, and little from the VM tests. Two things keep
evaluation cheap:

- **One package set for every test system.** The NixOS systems of the
  evaluation checks import [`tests/shared-pkgs.nix`](tests/shared-pkgs.nix). It
  sets `nixpkgs.pkgs` to the flake's own package set, as NixOS VM tests do for
  their nodes. With `nixpkgs.hostPlatform` instead, each system instantiates
  nixpkgs again and evaluates every package it uses again. The derivations are
  the same either way: every check kept its `drvPath`. `just hygiene` fails if
  a test sets `nixpkgs.hostPlatform` (or another platform option of its own).
- **Several smaller processes.** `just flake-eval-all`
  ([`scripts/flake-eval`](scripts/flake-eval)) evaluates what `nix flake check
  --no-build` evaluates for this system, in shares of a few processes. The
  pre-push hook, `just check` and the `lint` job of CI run it.
  `FLATNIX_EVAL_CHUNKS` sets the number of shares and `FLATNIX_EVAL_JOBS`
  (default 2) how many run at once. Memory grows with jobs divided by shares.
  More shares repeat more of the shared work, such as nixpkgs itself. A failed
  share is evaluated again check by check, so that the output names the failing
  checks. Each process is a pure evaluation of one output of `.#` (`nix eval
  .#checks.<system> --apply ...`), as in `nix flake check` and `nix build`. An
  impure expression such as `builtins.currentSystem` fails here too. `just
  flake-eval` leaves out the VM tests (`vm-*` and their aliases) for a quicker
  look.

A single check, or one CI group, only evaluates what it needs, because the
flake's `checks` is a lazy attribute set. `nix build
.#checks.x86_64-linux.vm-basic` evaluates `vm-basic` and nothing else of
`checks`. `nixos-basic` is the same value as `vm-sandbox`, so it is evaluated
once.

Measured with [`scripts/eval-cost`](scripts/eval-cost) (wall time, peak
memory of the largest process, and Nix's own `NIX_SHOW_STATS` counters)
on x86_64, nixos-unstable as locked. The times are rough, but the thunk
counts are exact.

| Evaluation | Before | After |
|---|---|---|
| `nix flake check --no-build` | 400 s, 12.7 GiB, 482 M thunks | 224 s, 11.2 GiB, 344 M thunks |
| `just flake-eval-all` (pre-push, `just check`, CI) | (the flake check above) | 148 s, at most 2.7 GiB per process, two at a time |
| `just flake-eval` (no VM tests) | (the flake check above) | 101 s, at most 2.7 GiB per process, two at a time |
| the `eval-*` and other non-VM checks, each alone, summed | 376 M thunks | 269 M thunks |
| `eval-warnings` alone | 48 M thunks | 27 M thunks |
| `eval-spawn-modes` alone | 30 M thunks | 17 M thunks |
| one VM test (`vm-basic`) | 9 s, 0.65 GiB, 5.2 M thunks | the same |
| one CI group (`session`, 5 tests) | 15 s, 1.3 GiB, 19 M thunks | the same |

To measure one evaluation:

```sh
scripts/eval-cost one-test eval --raw .#checks.x86_64-linux.vm-basic.drvPath
scripts/eval-cost flake-check flake check --no-build
```

### Evaluating on another machine

The evaluation needs a few GiB of memory (the table above). To run it on
another machine instead, set `FLAKE_CHECK_NIX` to a command that runs `nix`
there. The command gets the arguments for `nix` and must run in a copy of the
working tree. It can be a wrapper that copies the tree to a remote machine over
SSH and runs `nix "$@"` in it:

```sh
FLAKE_CHECK_NIX=/path/to/remote-nix git push
```

`scripts/flake-eval` then runs each of its `nix eval` commands with
`$FLAKE_CHECK_NIX` (split into words) in place of `nix`. Everything else the
hook runs stays local. Unset, it runs `nix`, as before. The wrapper copies the
working tree and not a commit. So `scripts/flake-eval` refuses to use it unless
the tree is clean (no changes, no untracked files). In the pre-push hook, HEAD
must also be the commit being pushed. The commit that is evaluated is then the
one that is pushed. The wrapper's machine must evaluate for the same system,
such as x86_64-linux. The copy must hold the tracked files only. A path flake
there sees every file it is given, but `.#` here sees only what git tracks.

## Branches

```text
feature branch  ->  development  ->  main
```

- Branch off `development`. Name the branch after the change, with the
  commit type as prefix: `feat/electron`, `fix/probe-references`,
  `docs/roadmap-v2`, `test/gpu`.
- Open the pull request against `development`. CI runs on every pull request
  (see [CI](#ci)). It runs lint, unit tests, every VM test and builds for
  x86_64 and aarch64 against nixos-unstable and the current stable release.
- Merge with auto-merge, so that the pull request merges once `ci-result`
  is green: `gh pr merge --auto --merge <number>`. The branch rules allow
  only merge commits. Auto-merge waits for the required check, not for a
  review, so request a review first if you want one.
  `gh pr merge --disable-auto <number>` cancels auto-merge.
- A release merges `development` into `main`. `main` is what users get
  from `github:WitteShadovv/flatnix`. Tags, release branches and fixes
  for released versions: [`docs/releasing.md`](docs/releasing.md).
- Do not force-push shared branches (`development`, `main`).

## CI

The workflow is [`.github/workflows/ci.yml`](.github/workflows/ci.yml). The
branch rules require one check, `ci-result`, which is green only if every
other job succeeded.

| Job | What it does | Waits for |
|---|---|---|
| `changes` | decides whether the pull request is documentation only and lists the VM test groups | - |
| `lint` | `just lint`, `just unit`, `just flake-eval-all` | - |
| `build-x86_64` | builds what the VM tests use from the flake (`prebuild` in [`tests/vm/ci-groups.json`](tests/vm/ci-groups.json)). Runs on `main` and `development` also push it to Cachix. | `changes` |
| `vm-tests` | the VM tests, one job per group | `build-x86_64` |
| `checks-x86_64` | every other package and every check that is not a VM test | `build-x86_64` |
| `build-aarch64` | every package and every check that is not a VM test (aarch64 runners have no KVM) | `changes` |
| `ci-result` | requires all of the above | all |

The `build-*` and `checks-*` jobs each run against nixos-unstable and
nixos-26.11. Unstable is the lock file's nixpkgs. The daily run takes today's
instead, so that a change in nixpkgs that breaks flatnix shows within a day.
Both branches are used by the `vm-tests` jobs, except in a pull request into
`development`, where they run against nixos-unstable only. GitHub runs at most
20 jobs at a time per account, and the second branch doubles the VM jobs. A
pull request into `main`, and so every release, runs the VM tests on both. So
do a pull request into any other branch, pushes to `main`, the daily run, the
database update's run (`workflow_call`) and a manual run (`workflow_dispatch`).
A change that breaks only on nixos-26.11 is therefore caught by the release
pull request at the latest. To test it earlier, run CI by hand on the branch,
or one group with `NIXPKGS_BRANCH=26.11 just ci-vm <group>`. `changes` resolves
the commits of nixos-26.11 and Home Manager's release-26.11 once, and every job
of the run builds those. A branch that moves during a run therefore neither
mixes revisions nor makes the VM jobs rebuild what `build-x86_64` built.

CI reads the packages and checks from the flake instead of a hand-written
list, so a new check is built without a workflow change.
`scripts/ci-build` skips only these:

- the VM tests, which run in groups (below)
- aliases of a VM test (`nixos-basic`, which `just hygiene` checks is the
  same derivation as `vm-sandbox`)
- the checks under `elsewhere` in `tests/vm/ci-groups.json`:
  `seccomp-sanitizers`, which the weekly fuzz workflow builds.

If the flake's packages or checks fail to evaluate, the job fails.

### VM test groups

The VM tests run in the groups of `tests/vm/ci-groups.json`, one job per
group and nixpkgs branch, instead of one job per test. The tests of a
group share a runner's Nix installation and downloads, and the number of
jobs stays within GitHub's concurrent-job limit. With one job per test,
jobs queued for minutes.

The groups are balanced by measured run time. `vm-zypak`, the longest at about
5 minutes, runs alone. Within a group, up to `parallel` tests run at once. The
runners have 4 CPUs and 16 GB, so it is 2 for VMs with 2 cores and 2 GB. It is
1 where a test's VM takes 4 CPUs. Each test's log is its own section, headed
with its name and result. A failure is named in the job's annotations and
summary, and the other tests of the group still run.

A new VM test goes into one group of `tests/vm/ci-groups.json`: `just hygiene`
fails until every `checks.*.vm-*` is in exactly one group, or under `ondemand`.
The on-demand tests run only when asked for, with `just test <name>`, `just
ci-vm <name>` or their own script. `vm-bench` launches three apps dozens of
times, wrapped and unwrapped, to measure launch time and memory for
[`docs/performance.md`](docs/performance.md). That is slow, and its numbers on
a shared runner say little, so `scripts/bench` (`just bench`) runs it rather
than every CI run.

The cost of grouping: re-running a failed job re-runs its whole group,
which takes a few minutes. To run one test alone, use `just test <name>`
with KVM, or `just ci-vm <name>` on GitHub.

### Why `build-x86_64` gates the VM tests

Every VM test uses the launcher, the seccomp filters, the Flathub database,
the wrapper builder, zypak and the probe. With a cold cache (after any
change to them), every VM job would build them at the same time. Built once
and pushed to Cachix first, they are downloaded by the VM jobs. The gate
adds the job's start-up time (about half a minute) to the critical path. In
return it saves one duplicate build per VM job, and a broken launcher build
fails once instead of on every runner. The other checks (`checks-x86_64`)
do not gate the VM tests. They run next to them.

### Binary caches in CI

Users substitute from the public Cachix cache (`CACHIX_NAME`, secret
`CACHIX_AUTH_TOKEN`). Whoever holds its token can upload any content under any
store path. A job that holds it could plant a changed launcher for every user
who trusts the cache. A pull request's job runs code nobody has reviewed yet:
its build scripts, tests and the workflow file itself.

So only reviewed code pushes to the public cache. In `ci.yml` and `vm-test.yml`
only these runs push: the daily run, a push to `main` and a manual run on
`main` or `development`. A pull request never does. Every other run only reads
the public cache. These are pull requests, manual runs on any other branch and
the commit that the Flathub database update proposes (`db-update.yml` passes it
no public token). The other workflows only read it already.

- **Default:** without a CI-only cache, those runs push nowhere. A pull
  request then builds what it changed in every job that needs it, which
  costs runner time, not correctness.
- **Optional CI-only cache:** set the repository variable `CACHIX_CI_NAME`
  and the secret `CACHIX_CI_AUTH_TOKEN` (a separate Cachix cache with its
  own write token, users never add it). Then those runs push to it and read
  both caches, so the VM test jobs substitute what `build-x86_64` built. A
  leaked CI token can poison only that cache, which only CI reads. Both must
  be set. With either missing, the runs fall back to the default.
- **Risk left:** a same-repository pull request can still read
  `CACHIX_CI_AUTH_TOKEN`, and anyone who can push a branch here can change
  a workflow. Pull requests from forks get no secrets at all.

### Fuzzing in pull requests

A pull request that changes `launcher/` also runs the fuzz workflow's job `pr`
([`.github/workflows/fuzz.yml`](.github/workflows/fuzz.yml)). It runs every
fuzz target for 8 seconds, from the committed seeds and the corpus of the last
weekly run. It takes about 5 minutes, about half of it building, and is not
part of `ci-result`. A crash shows as a red check with the input in the log,
but does not block a merge on its own. The seed replay in `just unit-launcher`,
which `ci-result` covers, stays the required check of the targets' properties
([`launcher/fuzz/README.md`](launcher/fuzz/README.md)).

### Running a VM test on GitHub

[`.github/workflows/vm-test.yml`](.github/workflows/vm-test.yml) runs one
VM test, or one CI group, on any pushed branch, the way a `vm-tests` job
does. Use it to debug a VM test without KVM of your own:

```sh
just ci-vm vm-spawn                 # the current branch, as pushed
just ci-vm session my-branch        # a whole CI group, on another branch
NIXPKGS_BRANCH=26.11 just ci-vm vm-cli
```

`just ci-vm` ([`scripts/ci-vm-dispatch`](scripts/ci-vm-dispatch)) needs
`gh`, logged in with the right to run workflows, and prints the URL of
the run. The run tests the branch as pushed, not your working tree. From
the web, use Actions, "VM test", "Run workflow".

GitHub offers a `workflow_dispatch` workflow only once its file is on the
default branch, `main`. Until a release has brought `vm-test.yml` there,
the workflow cannot be started on any branch. After that, the version of
the file on the chosen branch is the one that runs.

### Documentation-only pull requests

A pull request into `development` or `main` may change only Markdown files at
the top level, under `docs/` or under `changelog.d/`. Then CI runs only
`changes` and `lint` and skips the builds and VM tests. `ci-result` accepts
those skips and no others. `docs/examples/` is excluded, because the
profile-schema check and the launcher's tests read it. The rule is in
[`scripts/ci-docs-only`](scripts/ci-docs-only).

The rule is safe because no build reads those files. `just hygiene` checks
this. It fails if a Nix path, an `include_str!` or `include_bytes!`, or a file
read in Rust or Python names a `.md` file or a `docs/` path other than
`docs/examples`.

The rule fails closed. Everything runs when:

- the list of changed files cannot be read, or is empty
- a file is renamed out of a non-documentation path (a rename counts under
  its old path too, so moving code into `docs/` is not documentation)
- any other file under `docs/` changes, or Markdown in any other directory
  (a README next to code, or in a directory added later)
- the pull request targets another branch, such as one stacked on another
  pull request. Retargeting it starts no new run, and a docs-only result
  would then vouch for the other branch's code.

Pushes to `main`, the daily run, manual runs and the Flathub database
update's run (`workflow_call`) always run everything.

All Nix builds in CI use `fallback = true`: a path that the binary cache
fails to deliver is built instead. A Cachix timeout once failed whole runs.

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org/):

```text
<type>(<scope>): <description>
```

- Types: `feat fix docs style refactor perf test build ci chore revert`.
- Scopes (optional): `launcher lib modules seccomp db tests probe docs ci flake`.
- The body says what changed and why, and which test shows that it works.

`git commit` without `-m` opens the template (`.gitmessage`). For a change
that users would notice, add a changelog fragment ([Changelog](#changelog)).

## Changelog

[`CHANGELOG.md`](CHANGELOG.md) is not edited by pull requests: two pull
requests that both add a line there conflict when the second is merged.
Each pull request adds a file of its own to `changelog.d/` instead:

```text
changelog.d/<name>.<type>.md
```

- `<name>`: the branch or the pull request number, in lower-case letters,
  digits and single hyphens (`allow-userns`, `128`).
- `<type>`: the section of [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
  the entry belongs to: `added`, `changed`, `deprecated`, `removed`,
  `fixed` or `security`.
- The file holds Markdown list items, written as they will read in
  `CHANGELOG.md`. To put them under a subsection of that type (such as
  `Steam` under `Added`), start the file with a `#### Steam` line.

```markdown
#### Steam

- What changed, as users will read it, with a link to its documentation
  ([docs/configuration.md](docs/configuration.md)).
```

Write links as seen from the top of the repository, where `CHANGELOG.md`
is. `just hygiene` checks the names and the contents of the fragments
(`scripts/changelog.py check`). Before a release, `just changelog` folds
every fragment into the `[Unreleased]` section of `CHANGELOG.md`, in file
name order, and deletes it. `just changelog --dry-run` prints the result
without changing anything. The section is then renamed for the release.

## Adding a per-app option

An option of `apps.<name>` is a choice such as `"allow"` or `"deny"`, a switch
or something with rules of its own. A new choice or switch needs these places:

1. `appType` in [`modules/common-options.nix`](modules/common-options.nix): the
   option with its type and description, for NixOS and Home Manager.
2. A row in [`lib/app-options.nix`](lib/app-options.nix) with `whenSet`, and an
   argument of `wrapPackage` in [`lib/wrapPackage.nix`](lib/wrapPackage.nix).
3. A row in `APP_OPTIONS` in
   [`wrap.py`](lib/mkprofile/flatnix_mkprofile/wrap.py) with the allowed values,
   the default, how entries merge and the key in the profile. The comment above
   the table explains the columns. The builder needs no other code. An option
   with rules of its own gets a method of `Plan` and the row names it.
4. The launcher: [`profile.schema.json`](launcher/profile.schema.json),
   `launcher/src/profile.rs` and the code that acts on the option.
5. The tests of both tables: `AppOptionTable` in `lib/tests/test_mkprofile.py`,
   `entry1` and `entry2` in `tests/eval/plumbing.nix`.
6. The docs: `docs/configuration.md`, `docs/interfaces.md` and
   `docs/profile-schema.md`.

A value for all apps also needs an option with the same name in
`common-options.nix`, a line in `wrapCfg.options` in `modules/wrap.nix`,
`for_all="options"` in the row of `APP_OPTIONS` and a line in `flips` in
`tests/eval/plumbing.nix`.

A new fact for the report goes into `Plan.manifest`, and into `GROUP_KEYS` and
`_row_lines` in `cli.py`. A fact about the whole package goes into
`PACKAGE_KEYS` and `_report_row` instead of `GROUP_KEYS`. The report refuses a
name that is not in its list.

`eval-option-plumbing` fails if the module has an option that one of the two
tables or `wrapPackage` lacks. It also fails if the value for all apps does not
arrive in the builder. `AppOptionTable` compares the values with the profile
schema.

## Deprecating options

Users set flatnix's options in configurations they update without reading
every changelog, so an option is never renamed or removed in one step:

- **The deprecation window** is counted from the release that first warns.
  While flatnix's version is 0.x, it is at least one minor release and at least
  one month, whichever is longer. From 1.0 on, it is at least two minor
  releases and at least three months, whichever is longer. A major release in
  which the option still works counts as one of the two ([docs/releasing.md
  5.1](docs/releasing.md#51-the-deprecation-window)).
- **A renamed option** keeps working for its deprecation window. Its old
  name is an alias that warns and passes the value on to the new option
  (`lib.mkRenamedOptionModule`).
- **An option whose feature is gone** is still accepted for its deprecation
  window. Setting it has no effect and warns, with a message that says what to
  use instead.
- **After the window**, either kind may become an error that names the
  replacement (`lib.mkRemovedOptionModule`). While the version is 0.x this can
  happen in a minor release, from 1.0 on in a major one ([docs/releasing.md
  1.1](docs/releasing.md#11-version-numbers)). A later minor release may drop
  its `removed` entry.
- A changed default is not a rename. It needs a changelog entry under `Changed`
  and, while the version is 0.x, a minor release. From 1.0 on it needs a major
  release if it narrows or widens a sandbox. Urgent security fixes that narrow
  one and Flathub database refreshes are exempt ([docs/releasing.md
  1.1](docs/releasing.md#11-version-numbers)). If it widens a sandbox, it also
  needs an entry in [`docs/security-tradeoffs.md`](docs/security-tradeoffs.md).
  An opt-in feature becomes a default only as [docs/releasing.md
  5.2](docs/releasing.md#52-promoting-an-opt-in-feature-to-a-default)
  describes.

Every such option has an entry in
[`modules/deprecated-options.json`](modules/deprecated-options.json), which
both modules read through
[`modules/deprecated-options.nix`](modules/deprecated-options.nix):

```json
{
  "renamed": [
    { "from": ["security", "flatnix", "oldName"], "to": ["security", "flatnix", "newName"],
      "since": "unreleased", "testValue": true }
  ],
  "deprecated": [
    { "option": ["security", "flatnix", "gone"], "since": "unreleased",
      "message": "Use security.flatnix.other instead.", "testValue": true }
  ],
  "removed": []
}
```

- `since` is `"unreleased"` until the release that ships the change. The
  release sets it to its version, such as `"0.2.0"`
  ([docs/releasing.md](docs/releasing.md)). The window is counted from it,
  and the check refuses any other value.
- `testValue` is a value of the option's type. The check
  `eval-deprecated-options` sets the old option to it in NixOS and in Home
  Manager. A renamed option must warn and pass the value on, a deprecated one
  must warn, and a removed one must fail with its message. For a renamed option
  it must differ from the new option's default, or the check could not tell
  that the value was passed on. The check fails when it does not.
- `"modules": ["nixos"]` or `["home-manager"]` limits an entry to one
  module (default: both). Any other name fails evaluation.
- An option appears in one list only. When an entry moves on (a renamed
  option becomes removed), move it. A copy fails evaluation.
- Entries are top-level options. An option inside a submodule such as
  `apps.<name>` cannot warn by itself. Rename it in the submodule's code
  and add a warning there, with a test.

Remove the old option from `modules/common-options.nix` in the same pull
request that adds its entry, because the two can't both declare it. Add a
changelog fragment of type `deprecated` (or `removed`) and update the
documentation to the new name.

## Tests

- A behaviour change in the launcher, the wrapper builder or the modules
  needs a test. Write a unit test where possible, and a VM test
  ([`tests/vm/README.md`](tests/vm/README.md)) for anything that depends on
  a real session: D-Bus, portals, Wayland, signals.
- VM tests run headless in QEMU inside the Nix build sandbox and never
  touch your desktop session. Do not test sandbox behaviour against your
  own session or your own `~/.var/app`.
- A parser change (key files, profiles, finish-args, D-Bus messages, the
  argv of the shim and of Spawn) should keep `just fuzz` quiet. A bug that
  fuzzing finds gets a unit test next to the code that fixes it
  ([`launcher/fuzz/README.md`](launcher/fuzz/README.md)).
- Some tests can't run everywhere, for example without user namespaces, a Nix
  store path or seccomp filters. Such a test prints a line `SKIPPED <test>:
  <reason>` and passes. A plain `cargo test` shows the line too. The helpers
  are `test_skip` in `launcher/src/lib.rs` and `skip` in
  `launcher/tests/common/mod.rs`. The launcher's dry-run launch tests need the
  flake's seccomp filters in `FLATNIX_TEST_SECCOMP_FILTERS`. `just
  unit-launcher` and the flake's build set it. A missing variable fails those
  tests instead of skipping them under CI (`CI` set) and in the flake's
  launcher build. The same holds with `FLATNIX_TEST_REQUIRE_SECCOMP_FILTERS`
  set to anything but empty, `0` or `false`. `just hygiene` runs
  `scripts/check-test-skips.py`, which reads each launcher source file on its
  own. In the body of a `#[test]` function it flags a bare `return` (`return;`,
  `else { return }`) and an `eprintln!`, which libtest hides. A `return` is
  fine if its line or the two code lines above call a skip helper. A call of a
  function of the same file that reports a skip itself counts as a skip call. A
  return that is no skip says why with `// skip-ok: <reason>`. The check is a
  heuristic: it does not see a `return Ok(())`, a `continue`, or an `eprintln!`
  in a helper the test calls. CI's unit-test step (`scripts/check-ci-skips.py`)
  fails on a `SKIPPED` line for a test that `scripts/ci-allowed-skips` does not
  name. It also fails on a `SKIPPED` line not of the form `SKIPPED <test>:
  <reason>` and on an entry there that did not skip. An entry marked `?` may do
  either, because its skip depends on the runner.
- A Python unit test skips with unittest's `skipTest` or `skipUnless`. `just
  unit` runs each Python test file through `scripts/pyunit.py`, which prints
  every skip as `SKIPPED <file>::<Class>.<test>: <reason>`, so the same
  allow-list covers it. A skip in `setUpClass` skips the whole class and prints
  one line, `<file>::<Class>.setUpClass`. An allow-list entry for it uses that
  name. The CI check also fails on a unittest summary (`OK (skipped=N)`) that
  counts more skips than `SKIPPED` lines came before it. That happens when a
  Python test file is added to `just unit` without the wrapper.
- Code that exists in both the launcher and the Python builder is tested
  against one shared fixture under `tests/fixtures/` that both test suites
  read (`flatpak-vectors.json`, `size-format.json`, `bind-destinations.json`).
- The differential probe ([`tests/probe/README.md`](tests/probe/README.md))
  compares a flatnix sandbox with real Flatpak. Its reference captures are
  scrubbed of personal and host-specific data. Check a recapture's diff
  before you commit it.

## Writing documentation

- Describe what the code does now. History goes in `CHANGELOG.md` and the
  git log.
- Keep the section numbers of the design documents (`docs/architecture.md`,
  `docs/spawn.md`, `docs/cli-sandbox.md`, `docs/wayland-only.md`,
  `docs/interfaces.md`, `docs/profile-schema.md`,
  `docs/security-tradeoffs.md`). Code comments cite them by number
  (`architecture.md 6.4`). Option descriptions and error messages name
  them by title (`"D-Bus proxy" in docs/architecture.md`). `just hygiene`
  checks that both resolve (`scripts/check-doc-citations.py`). A number
  of `security-tradeoffs.md` is a section of one of the files under
  `docs/security-tradeoffs/`. When you change a heading's text, update
  every link to its anchor.
- `just hygiene` checks the links (`scripts/check-md-links.py`): every relative
  link in a Markdown file and its anchor, and every repository path with an
  anchor in code, comments and messages (`docs/cli-sandbox.md#<anchor>`). It
  also checks every section number cited after `security-tradeoffs.md`. Anchors
  are the ones GitHub makes from the headings.
- Copy report lines and error messages exactly as the code prints them,
  and update the docs in the same commit when the code changes them.
- Every security trade-off has one entry in
  [`docs/security-tradeoffs.md`](docs/security-tradeoffs.md). Other pages link
  to it. That page is the introduction, the contents and the quick-reference
  table. Each numbered section is a file of its own under
  `docs/security-tradeoffs/` (`01-kernel-surface.md`, ...), so that pull
  requests that change different sections do not conflict. A new entry goes
  into its section's file, with a line in the contents. If it has a default you
  can change, it also gets a row in the "At a glance" table. Code and messages
  cite an entry as `docs/security-tradeoffs.md 2.3`.
- Use British spelling (behaviour, sanitise, licence as a noun).

## Repository layout

```text
flake.nix               packages, lib, modules, overlay, checks, devShell
launcher/               flatnix-run (Rust): profile to bwrap argv, instance dir, D-Bus proxy, Wayland, portals
  profile.schema.json   the profile format (docs/profile-schema.md)
  fuzz/                 cargo-fuzz targets for the parsers (launcher/fuzz/README.md)
lib/                    wrapPackage and related functions (Nix), the wrapper builder flatnix-mkprofile (lib/mkprofile, Python)
  data/                 curated app ID aliases, built-in excludes, nixpkgs-specific permission fixes
modules/                NixOS and Home Manager modules (shared options in common-options.nix), the app index
migrate/                flatnix-migrate (Python): copies existing app data into ~/.var/app/<appId>
seccomp/                Flatpak's setup_seccomp() ported to a generator, and the pre-generated filters
db/                     Flathub database snapshot, scraper and refresh script
zypak/                  zypak with flatnix's patches, for Chromium and Electron apps (docs/spawn.md 6)
tests/vm/               NixOS VM tests
tests/probe/            sandbox probe and the flatnix-vs-Flatpak comparison
tests/flake-checks.nix  the other integration checks
scripts/                CI and pre-push helpers (check-changed, ci-build, ci-docs-only, ci-vm-group), the link checker, the changelog fragment tool, the version tool, the reproducibility check
nix/devshell.nix        the development shell (linters, formatters, test runners, git hooks)
nix/fuzzshell.nix       the fuzzing shell (nix develop .#fuzz: cargo-fuzz, GLib)
docs/                   design documents, the profile schema, security trade-offs (docs/security-tradeoffs/)
examples/               copy-paste configurations, evaluated by the `examples` check (examples/README.md)
templates/              `nix flake init` templates: default (NixOS), home-manager (standalone)
changelog.d/            changelog fragments, one per pull request (CONTRIBUTING.md, "Changelog")
VERSION                 the project version, which every component has (docs/releasing.md 1.1)
```

## Code and licence

- Rust: `cargo fmt`, clippy with `-D warnings`, `cargo doc` without
  warnings (module docs as `//!`). Python: standard library
  only in `lib/mkprofile` and `db/`, `ruff`. Nix: `nixfmt`, `deadnix`,
  `statix`. C: `clang-format`.
- flatnix is GPL-3.0-or-later. By contributing you agree that your
  contribution is licensed under GPL-3.0-or-later. Start every new source
  file with `SPDX-License-Identifier: GPL-3.0-or-later`. A file that
  cannot carry a header gets an entry in `REUSE.toml` (`reuse lint`, in
  `just hygiene`, checks both).
- Code ported from Flatpak (LGPL-2.1-or-later) keeps Flatpak's copyright
  notice and names the upstream file. Its header also says that it is
  derived from Flatpak and distributed under GPL-3.0-or-later, as section 3
  of the LGPL-2.1 permits. Copy the note from an existing ported file such
  as `launcher/src/run/exports.rs`.
- `seccomp/src/flatpak-syscalls-private.h` stays a verbatim upstream copy
  with its LGPL-2.1-or-later notice.
- No personal data in commits: no user names, home paths, host names or
  machine IDs in code, tests or captured references.

### Code derived from Flatpak

Parts of flatnix are ported from Flatpak, which is LGPL-2.1-or-later. Section 3
of the LGPL-2.1 lets anyone who receives LGPL-2.1 code apply the GNU GPL
version 2, or any later version, to it instead. flatnix uses that option and
distributes its Flatpak-derived code under GPL-3.0-or-later. Each derived file
says so in its header and keeps Flatpak's copyright notices:

- `seccomp/src/flatnix-seccomp-gen.c` is a port of `setup_seccomp()` from
  Flatpak's `common/flatpak-run.c`, and
  `seccomp/src/flatpak-syscalls-private.h` is a verbatim copy of Flatpak's
  header (pinned commit in [`seccomp/README.md`](seccomp/README.md)). That
  header keeps its LGPL-2.1-or-later notice, and its licence text is in
  `seccomp/COPYING.LGPL-2.1`. LGPL-2.1-or-later code can be part of a
  GPL-3.0-or-later program
- the launcher's sandbox setup (`launcher/src/run/`, `launcher/src/context/`,
  `launcher/src/util.rs`) ports parts of `flatpak run`. Each ported file
  names its upstream files and their copyright holders in its header
- `lib/mkprofile/flatnix_mkprofile/context.py` ports the permission
  (context) parts of Flatpak's `common/flatpak-context.c`
- `launcher/src/context/tests.rs` and `lib/tests/test_mkprofile.py` port
  Flatpak's `flatpak_permissions_test_*` cases.

The templates in `templates/` and the configurations in `examples/` are under
the MIT No Attribution licence (MIT-0, see `LICENSES/MIT-0.txt`). A
configuration made from them can be used under any licence without keeping a
notice.
