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

`<version>` and `<line>` stand for the version scheme, which is not fixed
yet; no release has been tagged so far. The table below lists the release
lines that still receive fixes, with their branch:

| Release line | Branch | Receives |
|---|---|---|
| (none yet) | | |

When a line stops receiving fixes, its row goes and the branch stays, so
that pinned inputs keep resolving.

## 2. Cutting a release

1. **Fold the changelog** on a branch off `development`:

   ```sh
   just changelog --dry-run   # look first
   just changelog             # folds changelog.d/* into [Unreleased] and deletes them
   ```

   Then rename `## [Unreleased]` in `CHANGELOG.md` to
   `## [<version>] - <YYYY-MM-DD>` and add a new, empty `## [Unreleased]`
   above it.
2. **Date the deprecations.** In
   [`modules/deprecated-options.json`](../modules/deprecated-options.json),
   replace `"since": "unreleased"` with the version. Entries whose `since`
   is at least one release old may now move on (section 5): a `renamed`
   or `deprecated` entry may move to `removed`, and a `removed` entry may be
   dropped. Move the entry, do not copy it: an option listed twice fails
   evaluation.
3. **Open the pull request** of steps 1 and 2 into `development`, and
   merge it once CI is green.
4. **Open the release pull request** from `development` into `main`. Its
   CI is the full run (section 4).
5. **Merge it** (a merge commit, as the branch rules require), then tag
   the merge commit on `main` and push the tag:

   ```sh
   git fetch origin main
   git tag -s v<version> -m "flatnix <version>" origin/main
   git push origin v<version>
   ```

6. **Publish the release** on GitHub from the tag, with the version's
   section of `CHANGELOG.md` as its notes.
7. **For the first release of a new line**, create its branch from the
   tag and add its row to the table in section 1:

   ```sh
   git push origin "v<version>^{commit}:refs/heads/release-<line>.x"
   ```

   Then protect the branch with the same rule as `development` and
   `main`: pull requests only, and `ci-result` required (section 4).
   CI's scheduled run and its runs on push cover `main` only, so a
   release branch is tested when a pull request into it opens; run the
   workflow on the branch by hand (`workflow_dispatch`) before a patch
   release to catch nixpkgs drift.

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

To release the fixes, fold the release branch's fragments with
`just changelog` on that branch, rename the section as in section 2, and
tag the release branch's merge commit as `v<version>`.

The fix's changelog fragment also stays in `development`, where the next
release from `main` would fold it a second time. After a patch release,
open a pull request into `development` that adds the patch release's
`CHANGELOG.md` section and deletes the fragments that section folded, so
that `CHANGELOG.md` on `development` lists every release once.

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

## 5. Option deprecations

The policy is in [CONTRIBUTING.md, Deprecating
options](../CONTRIBUTING.md#deprecating-options): a renamed option keeps
working, with a warning, for at least one release, and an option whose
feature is gone is still accepted, with a warning, for at least one
release before setting it becomes an error. The list is
[`modules/deprecated-options.json`](../modules/deprecated-options.json),
and the check `eval-deprecated-options` evaluates every entry in NixOS and
in Home Manager. A release is when entries move on (section 2, step 2).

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
(`seccomp-golden`).

## 7. Rolling back

Users go back to an earlier generation, pin the flatnix input to an
earlier commit or tag, or turn off one app's sandbox:
[updates.md, Rolling back](updates.md#4-rolling-back).
