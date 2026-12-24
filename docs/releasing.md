# Releasing flatnix

This page is for maintainers: how a release is cut, how fixes reach a
released version, what CI must pass first, and how options are retired.
Users who want to go back after an update read
[Rolling back](updates.md#4-rolling-back) in `updates.md`.

## 1. Branches, tags and versions

```text
feature branch  ->  development  ->  main  ->  tag v<version>
                                         \
                                          release-<line>.x  ->  tag v<version>
```

- **`development`** takes every pull request ([CONTRIBUTING.md,
  Branches](../CONTRIBUTING.md#branches)).
- **`main`** is what `github:WitteShadovv/flatnix` gives users. A release
  is the merge of `development` into `main`, and its tag.
- **Tags** are named `v<version>` and point to a merge commit on `main`
  (or a commit on a release branch, section 3). A tag is never moved or
  deleted once pushed: users pin it in their lock files.
- **Release branches** are named `release-<line>.x`, where `<line>` is the
  part of the version number that stays the same across the fixes of one
  release line. A release branch is cut from the first tag of its line and
  takes fixes only (section 3).

### 1.1 Version numbers

flatnix uses [Semantic Versioning](https://semver.org/):
`<version>` is `<major>.<minor>.<patch>`, and its tag is `v<version>`.
flatnix is at version 0.4: the project is young, has one maintainer and has
had no outside security review. The first release was `v0.1.0`.

**The components have the project's version.** The launcher
(`flatnix-run` and the `flatnix` command), `flatnix-mkprofile`,
`flatnix-migrate` and `flatnix-seccomp-gen` are not versioned on their
own: each has the version of the release it ships in. The one source is
the file [`VERSION`](../VERSION) at the top of the repository. The Nix
packages read it. The places that cannot read it keep a copy: the
launcher's `Cargo.toml` and the two `Cargo.lock` files that record it,
and the `VERSION` constant of the two Python tools, which also run from
the source tree. [`scripts/version.py`](../scripts/version.py) lists the
copies; `just hygiene` fails when one differs from `VERSION`, and the
flake check `eval-versions` fails when a package or `Cargo.toml` does.
`flatnix-seccomp-gen` adds the pinned Flatpak commit it was ported from
(`<version>-flatpak.<commit>`). Two versions are not the project's: zypak
keeps its upstream version, and the fuzzing crate in `launcher/fuzz`,
which is never released, stays at `0.0.0`.

Between releases, `VERSION` on `development` keeps the version of the
last release made from it, not the next one: which number the next
release gets depends on what it contains (minor or patch, below), and
that is decided when it is cut.

**While the version is 0.x**, options and defaults may still change
between minor releases:

- **Minor** (`0.2.0`): new options and features (off by default if they
  are opt-in), and breaking changes: an option renamed, deprecated or,
  after its deprecation window (section 5.1), removed; a changed default,
  also one that narrows or widens what a sandbox may do. Every such
  change has a changelog entry under `Changed` or `Removed` that says
  what changes for users and how to keep the old behaviour, and options
  go through the deprecation mechanism (section 5.1), never away in one
  step.
- **Patch** (`0.1.1`): bug fixes, security fixes and database refreshes
  only (section 3).

**From 1.0 on**, a breaking change needs a new major version:

- **Major** (`2.0.0`): an option removed (after its deprecation window,
  section 5.1), or a changed default that narrows or widens what a
  sandbox may do. A default that narrows a sandbox breaks apps that
  relied on the access; one that widens it changes what users agreed to.
  Both need a new major version, whichever way they go.
- **Minor** (`1.1.0`): new options, new features (off by default if they
  are opt-in), options renamed or deprecated with a warning (section 5.1),
  and anything else that leaves a working configuration working with the
  same sandboxes.
- **Patch** (`1.0.1`): bug fixes, security fixes and database refreshes
  only (section 3).

In either case, two kinds of change may still narrow or widen a sandbox
in a patch release, and they are the only exceptions to the rules above:

- **A security fix that has to narrow a sandbox at once.** Its changelog
  entry goes under `Security` and says what stops working and how to get
  it back.
- **A Flathub database refresh** (`db/`). An app's permissions come from
  its Flathub manifest, so when Flathub changes the manifest a refresh
  narrows or widens that app's sandbox. flatnix's own defaults do not
  change, and the change is reported on activation
  ([updates.md 2.2](updates.md#22-on-activation-and-on-demand)).

**The move to 1.0** happens when both of these hold, and not before:

- **An outside security review** of a tagged 0.x release
  ([security-audit-scope.md](security-audit-scope.md)) is done, its
  report is published, and each finding is fixed or documented as a
  trade-off in [security-tradeoffs.md](security-tradeoffs.md).
- **The option set is stable**: no rename or removal is planned, every
  entry in `modules/deprecated-options.json` has passed its deprecation
  window, every option is documented, and the default of each opt-in
  feature has been decided (section 5.2). Until then, a minor release may
  still change options and defaults as described above.

A **release line** is `<major>.<minor>`, so `<line>` is, for example,
`0.1`, and its branch `release-0.1.x` takes the `0.1.<patch>` releases.
The table below lists the release lines that still receive fixes, with
their branch:

| Release line | Branch | Receives |
|---|---|---|
| 0.4 | `release-0.4.x` | bug fixes, security fixes and database refreshes (section 3) |
| 0.3 | `release-0.3.x` | bug fixes, security fixes and database refreshes (section 3) |
| 0.2 | `release-0.2.x` | bug fixes, security fixes and database refreshes (section 3) |
| 0.1 | `release-0.1.x` | bug fixes, security fixes and database refreshes (section 3) |

When a line stops receiving fixes, its row goes and the branch stays, so
that pinned inputs keep resolving.

## 2. Cutting a release

1. **Set the version and fold the changelog** on a branch off
   `development`. `just version` writes the new version to `VERSION` and
   to every copy of it (section 1.1):

   ```sh
   just version <version>     # e.g. 0.2.0, without the v
   ```

   Then fold the changelog:

   ```sh
   just changelog --dry-run   # look first
   just changelog             # folds changelog.d/* into [Unreleased] and deletes them
   ```

   Then rename `## [Unreleased]` in `CHANGELOG.md` to
   `## [<version>] - <YYYY-MM-DD>` and add a new, empty `## [Unreleased]`
   above it.
2. **Date the deprecations.** In
   [`modules/deprecated-options.json`](../modules/deprecated-options.json),
   replace `"since": "unreleased"` with the version (`"0.2.0"`, without
   the `v`). Entries whose deprecation window has passed may now move on
   (section 5.1): a `renamed` or `deprecated` entry may move to `removed`
   in a minor release while the version is 0.x and in a major release from
   1.0 on, and a `removed` entry may be dropped in a later minor release.
   Move the entry, do not copy it: an option listed twice fails
   evaluation.
   Deprecated option *values* are not in that file: each is marked in
   `modules/common-options.nix` with a comment `since: unreleased, <next
   version>` next to the value (search for `since: unreleased`). Replace
   it with the version in the same way, and drop the value once its
   window has passed. Today the only deprecated value is
   `"report-only"` of `desktopComponents`, deprecated since 0.3.0.
3. **Open the pull request** of steps 1 and 2 into `development`, and
   merge it once CI is green. `just hygiene` and the check
   `eval-versions` fail if a copy of the version was missed.
4. **Open the release pull request** from `development` into `main`. Its
   CI is the full run (section 4).
5. **Merge it** (a merge commit, as the branch rules require), then tag
   the merge commit on `main` and push the tag:

   ```sh
   git fetch origin main
   git tag -s v<version> -m "flatnix <version>" origin/main
   git push origin v<version>
   ```

6. **Publish the release** on GitHub from the tag. Its notes are the
   version's section of `CHANGELOG.md`, printed by:

   ```sh
   just release-notes <version> > notes.md
   ```

   The changelog links to the documentation with paths relative to the
   repository (`docs/configuration.md`), which do not resolve on the
   release page. The command leaves out the section's heading and turns
   every such link into an absolute link to the file at the tag
   (`https://github.com/WitteShadovv/flatnix/blob/v<version>/docs/configuration.md`),
   so that the notes point to the documentation of that release. Links
   to other sites are left as they are.
7. **For the first release of a new line** (a `.0` patch number, such as
   `0.2.0`), create its branch from the tag and add its row to the table
   in section 1:

   ```sh
   git push origin "v<version>^{commit}:refs/heads/release-<line>.x"
   ```

   Then protect the branch with the same rule as `development` and
   `main`: pull requests only, and `ci-result` required (section 4).
   CI's scheduled run and its runs on push cover `main` only, so a
   release branch is tested when a pull request into it opens; run the
   workflow on the branch by hand (`workflow_dispatch`) before a patch
   release to catch nixpkgs drift.
8. **Keep the upgrade check on a recent release.** The check
   `eval-previous-release` evaluates a released flake template against
   `development`. That is what a user who made their system from it gets
   when they update the flatnix input. It fails once its fixture is more
   than one release line older than `VERSION` (a 0.3.x template once
   `VERSION` is 0.5.0). After a release,
   in a pull request into `development`, copy the tag's template there
   and name the tag in its `release` file:

   ```sh
   git show v<version>:templates/default/flake.nix > tests/fixtures/previous-release/flake.nix
   git show v<version>:templates/default/configuration.nix > tests/fixtures/previous-release/configuration.nix
   echo v<version> > tests/fixtures/previous-release/release
   ```

   A change that should break the old template on purpose (a removed
   option, a new assertion) gets its expected message asserted in
   `tests/eval/previous-release.nix`, as the one-package-per-app-ID
   assertion is.

## 3. Fixes for a released version

A release branch takes:

- bug fixes and security fixes;
- Flathub database refreshes (`db/`), which only change permissions as
  Flathub changes them, and are reported on activation
  ([updates.md 2.2](updates.md#22-on-activation-and-on-demand)).

Lock-file updates are not on this list yet. The flake's `nixpkgs` input
follows nixos-unstable, so any lock update on a release branch moves it
to newer packages; which nixpkgs a release branch should follow is not
decided.

It does not take new options, changed defaults, renamed or removed
options, or new features: those wait for the next release from `main`.
This holds while the version is 0.x too: breaking changes go into the
next minor release, never into a release branch. A security fix that has
to narrow a sandbox at once is a bug fix here, not a changed default
(section 1.1).

A fix lands in `development` first, with its test and changelog fragment,
and is then copied to each release branch that needs it:

```sh
git switch -c fix/<name>-<line> origin/release-<line>.x
git cherry-pick -x <commit>...
```

Open the pull request into `release-<line>.x`. A pull request into a
branch other than `development` runs the VM tests on both nixpkgs
branches (section 4). Only when the fix does not apply to `development`
(the code is gone there) does it go to the release branch alone; the
pull request says why.

To release the fixes, set the patch version with `just version` and
fold the release branch's fragments with `just changelog` on that
branch, rename the section as in section 2, tag the release branch's
merge commit as `v<version>`, and publish its notes as in section 2,
step 6.

The fix's changelog fragment also stays in `development`, where the next
release from `main` would fold it a second time. After a patch release,
open a pull request into `development` that adds the patch release's
`CHANGELOG.md` section and deletes the fragments that section folded, so
that `CHANGELOG.md` on `development` lists every release once.

A patch release of the newest line also goes to `main`, because `main` is
what `github:WitteShadovv/flatnix` gives users: without this, users who do
not pin a tag get none of the patch release's fixes. After the tag, open a
pull request from `release-<line>.x` into `main` and merge it with a merge
commit (not squashed), so that the tag stays reachable from `main`. Older
lines are not merged into `main`.

## 4. What CI must pass

The branch rules require one check, `ci-result`, which is green only when
every job of [`.github/workflows/ci.yml`](../.github/workflows/ci.yml)
succeeded ([CONTRIBUTING.md, CI](../CONTRIBUTING.md#ci)). For a release
pull request (into `main` or a release branch) that run is the widest one:

- `lint`: every linter, the unit tests, and every output of the flake
  evaluates (`just lint`, `just unit`, `just flake-eval-all`);
- `build-x86_64`, `checks-x86_64` and `build-aarch64`: every package and
  every check that is not a VM test, on x86_64 and aarch64, against
  nixos-unstable (the lock file) and the current stable nixpkgs;
- `checks-x86_64` also builds one wrapper and its flatnix inputs a second
  time and compares them (section 6);
- `vm-tests`: every VM test group, against both nixpkgs branches (a pull
  request into `development` runs them against nixos-unstable only).

The app matrix ([app-matrix.md](app-matrix.md)) runs weekly against the
locked nixpkgs and daily against nixos-unstable, and is not part of
`ci-result`. Before a release, compare its latest locked results with
those of the previous release; a new failure is a regression to look at
before tagging.

The probe's Flatpak comparison ([`tests/probe/README.md`](../tests/probe/README.md),
"How new the references are") holds flatnix to captures of a real
Flatpak sandbox, which only someone with a Flatpak installation can
take again. They may lag by one release line: `probe-compare` fails
once they were taken before the previous line. Before a release, take
them again with `tests/probe/make-references.sh` if the launcher changed
since, and before the release after next, you must.

## 5. Deprecations and changed defaults

### 5.1 The deprecation window

The policy is in [CONTRIBUTING.md, Deprecating
options](../CONTRIBUTING.md#deprecating-options). A renamed option keeps
working, with a warning, and an option whose feature is gone is still
accepted, with a warning, for its deprecation window, counted from the
release that first warns. The window depends on the version (section
1.1):

- **While the version is 0.x**: at least one minor release and at least
  one month, whichever is longer. An option deprecated in `0.2.0`
  (released, say, on 1 March) still works in `0.3`, and not before
  1 April. After that, setting it may become an error in a later minor
  release.
- **From 1.0 on**: at least two minor releases and at least three months,
  whichever is longer. An option deprecated in `1.2.0` (released, say, on
  1 March) still works in `1.3` and `1.4`, and not before 1 June. After
  that, setting it may become an error, and only in a major release.

The releases are counted after the one that first warns, and the option
must still work in each of them. A major release counts when the option
still works in it: an option deprecated in `1.4.0` and followed by
`2.0.0` and `2.1.0` has had its two releases once `2.1.0` is out. The
release that makes the option an error never counts. Patch releases do
not count. An option deprecated while the version is 0.x keeps the 0.x
window, also when the next release is `1.0.0`.

The list is
[`modules/deprecated-options.json`](../modules/deprecated-options.json).
Each entry's `since` is `"unreleased"` until a release ships it, then that
release's version; the window is counted from it, and the release's date
is in `CHANGELOG.md`. The check `eval-deprecated-options` evaluates every
entry in NixOS and in Home Manager, and refuses a `since` that is neither
`"unreleased"` nor a version. It cannot know dates, so whether the window
has passed is checked by hand when a release is cut (section 2, step 2).

### 5.2 Promoting an opt-in feature to a default

Opt-in features stay off by default. One may become a default only when
all of these hold:

- it has been in at least one full release line as an opt-in: released
  in a minor release, and still opt-in when the next minor release is
  cut, with no open bug report against it that the change would spread;
- VM tests cover it, both on and off, and CI runs them;
- an app matrix run ([app-matrix.md](app-matrix.md)) with the feature on
  for every app shows no new failures compared with the run without it,
  and the results are recorded;
- its entry in [security-tradeoffs.md](security-tradeoffs.md) exists and
  is updated for the new default: what changes for users who never set
  the option, and how to keep the old behaviour;
- it ships in a new minor release, or, from 1.0 on, in a new major
  release if it narrows or widens a sandbox (section 1.1), with a
  changelog entry under `Changed` that names the option and how to turn
  it off.

No default may let anything the app controls widen its sandbox, or ask
the user to widen it. Features that are opt-in because they widen access
for an app stay opt-in.

## 6. Reproducibility

flatnix aims for builds that give the same bytes on every builder of the
same inputs, so that a substituted wrapper can be checked by building it
again. [`scripts/check-reproducible`](../scripts/check-reproducible)
(`just reproducible`) tests this for one wrapper, on one machine:

- it builds (or substitutes) `checks.<system>.reproducible-wrapper`, the
  gnome-calculator wrapper of `flatnix.lib.wrapPackage` with the defaults;
- it builds it again with `nix build --rebuild`, which fails when the two
  outputs differ;
- with `--inputs`, it does the same for the flatnix derivations the
  wrapper is built from: the launcher, the wrapper builder, the seccomp
  filters and the Flathub database.

CI runs `scripts/check-reproducible --inputs` once per run, against
nixos-unstable only. The check does not cover other kinds of wrapper
(Electron apps, FHS mode, CLI sandboxes), the stable nixpkgs branch, or
the rest of the wrapper's closure, and it builds twice on the same
runner, so differences between machines go unseen. It takes a few minutes, most of it the launcher compiled a
second time. When it fails, Nix keeps the second build as
`<output>.check`; `diffoscope <output> <output>.check` shows what differs.
The seccomp filters are also compared with recorded hashes
(`seccomp-golden`) and with the filters of nixpkgs' Flatpak
(`seccomp-flatpak-parity`).

## 7. Rolling back

Users go back to an earlier generation, pin the flatnix input to an
earlier commit or tag, or turn off one app's sandbox:
[updates.md, Rolling back](updates.md#4-rolling-back).
