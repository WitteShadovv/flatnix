# Updates and the Flathub database

Read this page to know what can change in your sandboxes when you update,
and how to review it. It matters most if you update unattended or pin the
flatnix input.

flatnix takes each app's default permissions from a vendored snapshot of
Flathub's metadata (`db/`). When you update nixpkgs, flatnix or the
snapshot, an app's sandbox can change without you asking for it. Flatpak
covers this with its "New permissions" prompt and its end-of-life handling.
This document describes what flatnix does instead:

1. how old the database is, shown in the report and as a warning;
2. which sandboxes a new generation widens or narrows, shown on activation,
   by `flatnix-permissions-diff`, optionally checked at evaluation time
   against a baseline, and optionally in a repository's pull requests;
3. what happens to apps that Flathub marks end-of-life or renames (EOL
   notices, and moving the data in `~/.var/app`).
4. how to go back when an update breaks something: the whole generation,
   the flatnix input, or one app.

Which checks are applied to the downloaded data itself is described in
[`db/README.md`](../db/README.md#what-is-verified-and-what-is-not).

## 1. Database age

**What.** The report (`flatnix report`, or the build attribute
`system.build.flatnixReport`, Home Manager: `home.flatnixReport`) has a
line like this at the top, below the Spawn line:

```
Flathub database: generated 2026-12-14T23:18:11Z (4199 apps); 5 days older than 2026-12-19 (the date
  of the nixpkgs you build with)
```

When the database is older than the limit below, an indented
`(CHECK: older than security.flatnix.databaseMaxAgeDays = 90: ...)` line
follows it.

Evaluation warns when the database was generated more than
`security.flatnix.databaseMaxAgeDays` days (default 90) before the
reference date.

**Reference date.** Evaluation never reads the clock, so a pure and an
impure evaluation (`--impure`, or channels without flakes) give the same
warnings and the same report. The reference is the date of the nixpkgs you
build with: the nixpkgs flake records it in `lib.trivial.versionSuffix`
(`.YYYYMMDD.<rev>`). A nixpkgs that is not a flake gives no reference date.
The report then says "age unknown" and nothing is checked at evaluation.
The age against the current date is checked at run time: `flatnix doctor`
warns when the installed database is older than the same limit
([Troubleshooting](troubleshooting.md)).

**Risk.** A database that is much older than the apps you install no longer
describes them. Permissions that Flathub added after the snapshot (an app
that now needs a portal or a device) are missing, so the app breaks.
Permissions that Flathub removed are still granted, so the sandbox is wider
than Flathub's.

**Default and why.** 90 days. CI refreshes the database every week, and a
reviewed pull request brings each refresh into `development`, so a current
flatnix is rarely more than a few weeks behind. Ninety days leaves room for
pinned or slow-moving flatnix inputs, and still warns before the gap between
the apps and their permissions grows to a whole nixpkgs release (six months).

**Who is affected.** Configurations that update nixpkgs but keep an old
flatnix input. If you update neither, nothing warns: the apps are as old as
the database.

**How to choose.**

| setting | when |
|---|---|
| `databaseMaxAgeDays = 90;` (default) | most systems |
| `databaseMaxAgeDays = 30;` | you follow nixos-unstable closely and update flatnix with it |
| `databaseMaxAgeDays = null;` | you pin flatnix on purpose and review the database yourself |

**Recommended.** Keep the default and update the flatnix input together
with nixpkgs (`nix flake update`).

**Evidence.** `tests/flake-checks.nix` `eval-updates`: a database dated
2001 warns, `null` does not, and the vendored database does not warn with the
nixpkgs it is tested with. The date arithmetic is tested against known dates
(`daysOf`, `dateOf` in `modules/wrap.nix`). `lib/tests/test_mkprofile.py`
`UpdateTrust.test_database_lines` tests the report lines.
`eval-no-impure-builtins` fails when a module or library file reads the
clock, the environment or the evaluating system.

## 2. Permission changes between generations

### 2.1 The manifest

Every generation records the sandboxes it contains:

- NixOS: `/etc/flatnix/permissions.json`, also
  `<system>/etc/flatnix/permissions.json` in every generation, for example
  `/nix/var/nix/profiles/system-42-link` or `./result`, and
  `system.build.flatnixPermissions`;
- Home Manager: `<generation>/flatnix-permissions.json`, next to
  `home-files`.

`flatnix-permissions-diff --write-manifest` writes it at build time from the
profiles of the generation's wrappers. It reads the wrappers of
`environment.systemPackages`, `users.users.*.packages` and `home.packages`,
GUI apps and CLI sandboxes alike. Per app it records the merged
permissions and options that the launcher applies, the base layer
(`flathub`, `strict`, `empty`), the package name and, when the package
sets it, its `meta.sourceProvenance`. It also lists, by name
(`unsandboxed`), the installed packages that have no flatnix sandbox:
packages that are excluded, wrappers that passed the package through
unwrapped (a build-time passthrough) and everything flatnix does not
wrap. For apps based on a
Flathub entry it also records that entry's own permissions (`flathub`),
which the baseline check (2.3) uses. Store paths are replaced by
`/nix/store/<path>`: they change on every update and never widen a sandbox,
because the store is world-readable. Building the manifest needs no
network and no import-from-derivation. It costs one small derivation per
generation.

The manifest is world-readable, like everything in `/etc`. It shows which
sandboxed apps are installed, including those in `users.users.<name>.packages`,
and their permissions. Other local users can already see that, because
`/etc/profiles/per-user/<name>` and the store are world-readable.

### 2.2 On activation, and on demand

With `permissionChanges.onActivation = true` (the default), activation
compares the running generation's manifest with the new one. This covers
`nixos-rebuild switch`, `test` and `dry-activate`, and `home-manager
switch`. It prints the apps whose sandbox changed:

```
flatnix: sandbox permission changes (/run/current-system -> this generation):
  org.example.Viewer (viewer-1.2 -> viewer-1.3): WIDENED
      + shared=network
      ~ sessionBus org.freedesktop.secrets: (unset) -> talk
  org.gnome.Calculator (gnome-calculator-49.1): narrowed
      - shared=network
  1 widened, 1 narrowed, 0 other changes, 0 new, 0 removed
```

The rules:

- **Widened**: a grant was added (`+ shared=network`), a restriction was
  removed (`- filesystems=!~/.ssh`), a bus name was raised
  (`see < talk < own`), or an option was relaxed. The options that count are
  `x11` (`deny < wayland-preferred < flatpak`), `spawn`
  (`none < sandbox < all`), `landlock` and `waylandSecurityContext`
  (`require < auto < off`), `readOnlyRoot`, `runtimeOverrides`,
  `hostTheming`, `a11yBus`, `documentPortal`, `dconf`, `userNamespaces`
  (`apps.<name>.allowUserNamespaces`), `dynamicLauncher`, `ioUring`
  (`deny < allow`), `network` (`no-lan < no-loopback <` unset), `audio`
  (`playback-only <` unset), `ephemeral` (turned off), `limits` (one
  raised or removed) and `extraEnvPassthrough` (a variable added).
- For CLI sandboxes these widen: a bind added to `cli.binds`; `nixStore`
  going from `closure` to `all`; `sessionBus`, `nixDaemon`,
  `userNamespaces` or `inheritPath` turned on; `nixDaemonTrust` going from
  `untrusted` to `inherit`, or `nixDaemonProxy` removed; one home per
  project turned off; and another project directory, project mode or set
  of root markers. A path added to `project.readOnly` or
  `project.readOnlyIfPresent` narrows, and so does removing the last root
  marker.
- **A change flatnix cannot judge counts as widened**, for example an
  option that only a newer flatnix knows. Its line ends with
  `(direction unknown, counted as widened)`.
- **Narrowed** is the opposite of widened.
- **Changed** means only environment variables, `systemdScope`,
  `notifyBlocked`, a CLI sandbox's shell or the base layer changed. A change of `meta.sourceProvenance`
  (`~ sourceProvenance: fromSource -> binaryNativeCode`) is also only a
  change, never a widening. A baseline written by an older flatnix, which
  has no such field, compares as before; a package that drops the
  attribute shows `~ sourceProvenance: fromSource -> (unset)`. Only the
  `lib.sourceTypes` names are shown; any other value shows as `(other)`.

- **Sandbox removed** (`SANDBOX REMOVED`, `unsandboxed` in `--json`): an
  app is gone from the sandboxed apps, but its package is still installed
  without a sandbox, because it was added to `exclude`, an update made
  flatnix pass it through unwrapped, or flatnix stopped wrapping it. This
  is the widest change there is. It counts as widened for `--exit-code`
  and the GitHub Action (2.4), and these apps are listed first. The
  package is matched by its `pname` (`lib.getName`). A new manifest
  written by an older flatnix has no `unsandboxed` list; the app is then
  only "removed".

Apps that were added or removed are listed as such. An app that Flathub
renamed (section 3) is compared with its entry under the old ID. A version
bump alone is not a change. Nothing is printed when nothing changed, on the
first activation of a generation that has a manifest, and at boot. The
comparison never fails the activation.

The same comparison works for any two generations, or before you switch:

```sh
nixos-rebuild build && flatnix-permissions-diff /run/current-system ./result
flatnix-permissions-diff /nix/var/nix/profiles/system-41-link /nix/var/nix/profiles/system-42-link
flatnix-permissions-diff --json OLD NEW        # machine-readable
flatnix-permissions-diff --exit-code OLD NEW   # exit 1 if an app was added, widened or lost its sandbox
```

`flatnix-permissions-diff` is installed with `security.flatnix.enable`.

**Trade-off.** This is a notice, not Flatpak's "Proceed?" prompt. A
declarative switch has no point at which to ask. To review before you
switch, use `dry-activate` or `nixos-rebuild build` with
`flatnix-permissions-diff`. To make an unreviewed change fail the
evaluation, use the baseline (2.3).

### 2.3 Baseline check at evaluation time (optional)

```nix
security.flatnix.permissionChanges = {
  baseline = ./flatnix-permissions.json;  # a copy of /etc/flatnix/permissions.json
  baselineCheck = "warn";                 # or "error"
};
```

At evaluation time, for every app in the baseline whose base layer is a
Flathub entry, flatnix compares the Flathub permissions that the baseline
recorded with the current database's entry for that app ID. It compares
`context`, `sessionBus`, `systemBus`, `usb` and `policy`, after
`archOverrides`. It lists every app whose entry changed, was renamed
(`eolRebase`) or disappeared:

```
security.flatnix: the Flathub permissions of these apps differ from
`permissionChanges.baseline` (/nix/store/…-flatnix-permissions.json):
  org.gnome.Calculator: +shared=network
```

`baselineCheck = "error"` turns the warning into a failed assertion.

**What it covers and what it does not.** It only reads the database and your
file, so it works before anything is built, without network and without
import-from-derivation. Because the app ID of a package is only known at
build time, it only covers the Flathub layer of the apps in the baseline.
These changes are not covered, and activation and `flatnix-permissions-diff`
show them instead:

- changes of your own `apps.*` settings;
- a package that now resolves to another app ID;
- newly installed apps;
- changes of flatnix's own policy layers.

**Who should use it.** Configurations that update flatnix unattended (CI,
auto-upgrade) and want a Flathub permission change to stop the update until
someone reviews it. Use `baselineCheck = "error"` for them. Refresh the file
after the review: copy `/etc/flatnix/permissions.json` of the new
generation.

**Default.** No baseline, so nothing is checked.

**New broad grants.** `broadGrantsCheck = "error"` is a narrower check that
covers what the baseline does not: it runs in the builder, after the app ID
is known, for every wrapped app, newly installed ones and those that now
resolve to another ID included. It fails the build when an app keeps a
broad filesystem grant of its Flathub entry (`home`, `host` and the like)
that no `apps.<name>.acknowledgedBroadGrants` lists, so an update that adds
one stops before the new generation is built. It does not look at any other
kind of permission. See
[security-tradeoffs.md 4.2](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants).

**Evidence.** `tests/flake-checks.nix` `eval-updates` covers a changed
entry, a removed one, an unchanged one, a strict app that is not checked,
and `error` mode. `permission-changes` builds two systems and diffs their
manifests: one app widened, one narrowed, `--exit-code` and `--json`.
`launcher/src/permdiff.rs` and `launcher/tests/permissions_diff_cli.rs`
hold the unit tests (classification, store-path normalisation,
`archOverrides`, renamed apps, activation mode, an app whose sandbox
disappears while its package stays installed). `tests/eval/warnings.nix`
checks that an excluded app is in the manifest's list of unsandboxed
packages.

### 2.4 In pull requests to your configuration (GitHub Action, optional)

If you keep your NixOS or Home Manager configuration in a GitHub
repository, the action `WitteShadovv/flatnix/.github/actions/permissions-diff`
shows which sandboxes a pull request changes, before anything is
switched. For each configuration you name, it builds the permissions
manifest (2.1) at the pull request's base and at its head, runs
`flatnix-permissions-diff --json` on the two, and writes the result to the
job summary. Nothing changes for repositories that do not add it.

```yaml
# .github/workflows/flatnix-permissions.yml in your configuration's repository
name: flatnix permissions
on: pull_request          # never pull_request_target
permissions:
  contents: read          # no write access, no secrets
jobs:
  diff:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@<commit>
        with:
          persist-credentials: false
      - uses: cachix/install-nix-action@<commit>
      - uses: WitteShadovv/flatnix/.github/actions/permissions-diff@<commit>
        with:
          configurations: |
            nixosConfigurations.laptop.config.system.build.flatnixPermissions
            homeConfigurations.me.activationPackage
          # the flatnix that the configuration already builds
          tool: nixosConfigurations.laptop.config.security.flatnix.package
          # fail-on-widen: "true"   # fail when an app is new, widened or unsandboxed
```

Pin every action in the job to a commit, this one and the third-party
ones alike: a tag can be moved. The inputs:

| Input | Default | Meaning |
|---|---|---|
| `configurations` | (required) | flake attributes, one per line: a manifest (`system.build.flatnixPermissions`, the cheapest), a NixOS system (`config.system.build.toplevel`) or a Home Manager generation (`activationPackage`) |
| `flake` | `.` | the flake's directory in the repository |
| `path` | `.` | where the repository is checked out |
| `base-ref` | the pull request's base | the commit to compare with (on `push`, the commit before); when the checkout is GitHub's merge commit of the pull request (the default of `actions/checkout`), its first parent, the base branch as it is now |
| `baseline` | none | compare with this manifest file instead of building the base (below) |
| `fail-on-widen` | `false` | fail the job when an app is new, widened or lost its sandbox, as `--exit-code` |
| `tool` | flatnix-run, built from the action's own source | a flake attribute whose output has `bin/flatnix-permissions-diff` |
| `upload-report` | `false` | upload the report as an artifact, for the comment (below) |

The outputs are `widened` (`"true"` or `"false"`) and `report`, the path of
the JSON report. A configuration that does not build at the base or at the
head, for example one the pull request adds, is reported as not compared
and fails the job. Base and head are built from the committed files of
each commit (`git archive`), so untracked files and submodules do not
count. They are built as `path:` flakes, so `self.rev`, `self.shortRev`
and `self.lastModified` are not those of a git flake: a configuration that
reads `self.rev` needs a fallback (`self.rev or "dirty"`), or it is
reported as not compared.

Use the action once per job. Its report has a fixed place in the job's
temporary directory and `upload-report` a fixed artifact name, so a second
use in the same job overwrites the first report and a second upload in
the same run is refused. Name all configurations in one use instead (up
to 100); the report lists each of them.

Building a manifest builds the configuration's wrappers and their
profiles. Without a binary cache that holds them, that takes about as long
as building the configuration's apps; the manifest attribute builds less
than the whole system.

**A pull request runs its own code.** The job evaluates and builds the
pull request's Nix code, and on `pull_request` the pull request can also
change the workflow file itself. The report therefore helps a reviewer
see what an honest change or a dependency update (a flake bump) does to
the sandboxes. It proves nothing about a pull request whose author wants
to hide a change: read the diff of `apps.*` settings as well. Run the job
on `pull_request` with `contents: read` and no secrets, never on
`pull_request_target`, which would run the pull request's code with a
write token and the repository's secrets.
[security-tradeoffs.md 4.16](security-tradeoffs/04-identity-permissions-and-data.md#416-permission-diffs-in-pull-requests-a-report-not-a-gate)
has the trade-off.

**A comment on the pull request (optional).** A `pull_request` job from a
fork has a read-only token and cannot comment. To get a comment, set
`upload-report: "true"` and add a second workflow that runs after the
first one with a token that can comment. It never checks out the pull
request:

```yaml
# .github/workflows/flatnix-permissions-comment.yml
name: flatnix permissions comment
on:
  workflow_run:
    workflows: [flatnix permissions]   # the name of the workflow above
    types: [completed]
permissions:
  actions: read          # download the report
  pull-requests: write   # comment
jobs:
  comment:
    if: github.event.workflow_run.event == 'pull_request'
    runs-on: ubuntu-latest
    steps:
      - uses: WitteShadovv/flatnix/.github/actions/permissions-diff-comment@<commit>
```

The report it downloads was written by the pull request's code, so the
comment action treats it as data. It checks the report's structure and
size, and the pull request number in it must name an open pull request of
the repository whose head is the commit the first run tested. Every app
ID, package name, change and configuration name is posted inside a code
block, where Markdown, HTML and `@` mentions do nothing. It keeps one
comment per pull request and updates it. A report too long for a comment
is cut, and the artifact keeps all of it for seven days.

**A team baseline.** A team can keep the manifests it has reviewed in a
shared repository and compare every change with them instead of with the
base build:

1. Commit a reviewed manifest, for example `flatnix/laptop.json`, a copy
   of `/etc/flatnix/permissions.json` or of the `flatnixPermissions`
   build. Protect it with a `CODEOWNERS` entry for the reviewers.
2. Run the action with `baseline: flatnix/laptop.json` and
   `fail-on-widen: "true"`. The baseline is read at the base commit, so a
   pull request that edits it is still compared with the reviewed
   version: widening a sandbox and updating the baseline in the same pull
   request fails until the baseline change is merged on its own, after
   review.
3. Configurations can import the same file as
   `permissionChanges.baseline` (2.3), so that a flake update that changes
   a Flathub entry also warns, or fails, at evaluation time on every
   machine.

With `baseline`, every listed configuration is compared with the same
file, so list one configuration per baseline, or several that are meant to
have the same sandboxes.

**Evidence.** `scripts/tests/test_permissions_diff_action.py` runs the
action's script on a throwaway repository with two commits and a stub
`nix` (widened, unchanged, a configuration that does not build, the
baseline read at the base commit, paths outside the repository refused),
with the real `flatnix-permissions-diff` when it is built. It checks the
report's validation, that untrusted strings stay inside code blocks, the
length limit, and the comment script against a stub `gh`: posted, updated,
and refused for a closed pull request, another commit, a report without a
number or a malformed one. The workflow
`.github/workflows/permissions-diff-action.yml` runs the action itself on
GitHub's runner against a two-commit fixture repository
(`tests/permissions-diff-action`) whose "configuration" is a manifest file:
it checks the outputs, the report, the job summary and `fail-on-widen`. A
real NixOS configuration is not built there; the manifest it would build
is covered by the `permission-changes` check (above).

## 3. End-of-life apps and renamed apps

Flathub marks an app end-of-life (`eol`, with a message), and sometimes
points the old ID's entry to another app (`eolRebase`). Flathub uses
`eolRebase` for two different things: a rename of the same program, and
an app that another program supersedes (an unmaintained app pointing to
its successor). The database does not say which one it is, so flatnix
decides from the package's own IDs: its metainfo ID, launchables,
`<provides>` and `<replaces>` IDs, and desktop file IDs.

- **The package matches the old ID.** It keeps the old ID, the old
  entry's permissions (no longer updated) and `~/.var/app/<old>`. The
  package is that program, and it may still use the old ID in its own
  code (GApplication ID, MPRIS and other bus names). Under the new ID
  those bus names would be refused, and a superseded app would run with
  another program's permissions and data directory. The report notes the
  ID that Flathub points to.
- **The package matches the new ID and itself declares the old ID** (for
  example `<replaces><id>org.example.Old</id></replaces>` in its
  metainfo, or a desktop file under the old name). This is a rename: the
  app gets the new ID, and the profile records `match.eolRebasedFrom`,
  so its data moves (3.2).
- **The package matches the new ID and does not declare the old one.**
  No data moves: the old ID may belong to another program.

An explicit `apps.<name>.appId` is used as it is, in every case.

### 3.1 Notices in the report

```
    org.example.New                          method=desktop-id  source=flathub provenance=unknown
        NOTE: Flathub renamed org.example.Old to org.example.New (end-of-life rebase: <message>);
          data in ~/.var/app/org.example.Old moves to ~/.var/app/org.example.New at the first launch
    org.example.Old                          method=metainfo    source=flathub provenance=unknown
        NOTE: Flathub moved org.example.Old to org.example.New (end-of-life rebase); this package
          still uses org.example.Old, so it keeps org.example.Old, that entry's permissions and
          ~/.var/app/org.example.Old
        NOTE: end-of-life on Flathub: <message>; its Flathub permissions are no longer updated
    org.example.Gone                         method=metainfo    source=flathub provenance=unknown
        NOTE: end-of-life on Flathub: <message>; its Flathub permissions are no longer updated
```

`report.json` has the same data in each group's `eol`
(`{message, rebasedFrom, rebasedMessage, rebasedTo}`).

### 3.2 Data migration

Without migration, a package update that moves an app to its new ID
would make its data look lost: the app would start with an empty
`~/.var/app/<new>`. So when the profile records `match.eolRebasedFrom`
(a rename, section 3), at launch `flatnix-run` does what Flatpak does
(`common/flatpak-run.c`, its `previous_ids` handling;
`launcher/src/run/appdata.rs`):

- When `~/.var/app/<new>` does not exist and `~/.var/app/<old>` does, it
  renames the old directory to the new name. It leaves a relative symlink
  `<old> -> <new>` in its place and prints one warning saying so.
- Every previous directory that exists is exposed read-write in the
  sandbox, as Flatpak does, so absolute paths that the app stored under the
  old name keep working.
- A failed migration is a warning, never a failed launch.
- An existing `~/.var/app/<new>` is never replaced. A symlink to the new
  name is never moved again.

**Deviation from Flatpak.** If the old ID is installed as a real Flatpak
(user or system installation), its directory is neither moved nor exposed.
Flatpak only ever migrates its own app. Here the old directory can belong
to an installed Flatpak of the old ID, whose data must stay its own. This is
the same rule that keeps an unverified app ID from taking over an installed
Flatpak's identity (`architecture.md` §6.1).

**Risk.** The data moves. Backups or scripts that name `~/.var/app/<old>`
keep working through the symlink. Tools that do not follow symlinks see a
link instead of a directory.

**How to opt out for one app.** Pin the old ID:
`security.flatnix.apps.<name>.appId = "<old ID>";`. An explicit app ID is
used as it is, so the app keeps its old ID and data, and gets the old
entry's (frozen) permissions. To undo a migration, remove the
symlink and rename the directory back, then pin the old ID.

**Caveat: two packages of one app.** The check for an installed Flatpak
of the old ID does not cover other flatnix wrappers: the launcher cannot
see which app IDs the other wrappers use. If one package keeps the old ID
(it ships the old ID, or you pinned it) and another package is a rename
to the new ID, the second one moves the first one's `~/.var/app/<old>` at
its first launch (when `~/.var/app/<new>` does not exist yet) and is given
access to it, so both share one data directory. Install one package per
app; one list cannot hold two packages with one app ID
([troubleshooting.md](troubleshooting.md#two-packages-with-one-app-id)).
If you need both, give the second an ID of its own that is neither the
old nor the new one.

**Evidence.** The unit tests in `launcher/src/run/appdata.rs` cover moving
the directory, the relative symlink, an existing new directory, a dangling
symlink to the new name, the most recent of several previous IDs, an
installed Flatpak of the old ID, dry runs and invalid IDs.
`lib/tests/test_mkprofile.py` `UpdateTrust` covers the report notices, and
`EolRebaseIdentity` covers the rename-or-keep rule against real database
entries: a superseded app and a renamed app whose package still ships the
old ID keep it, a package that declares its old ID is a rename, and a
successor that does not declare it moves no data.

### 3.3 When an app's ID changes

An app's ID can also change without a Flathub rename: a flatnix update
changes how a package is matched, a database update adds or drops an
entry, or you set or remove `apps.<name>.appId`. One case is the upgrade
from 0.2 to 0.3. Since 0.3.0 a match by the curated alias table needs a
second signal of the package. An app that only the alias matched then gets
another ID: its own, or `org.flatnix.<pname>`.

The launcher moves data only for a Flathub rename (3.2). For any other
change the app starts empty under `~/.var/app/<new>`. Its settings, logins
and portal permissions stay with the old ID, and `~/.var/app/<old>` is
left as it was.

**How you see it.** `flatnix-permissions-diff`, and the summary that
activation prints (2.2), report such an app once, as an app ID change,
instead of "removed" plus "new app". This happens when the only entry of a
package goes away and the only new entry is of the same package:

```
  org.flatnix.example (example-1.2 -> example-1.3, app ID changed from org.example.Example): changed
      ~ app ID: org.example.Example -> org.flatnix.example. Its data stays in ~/.var/app/org.example.Example, ...
```

The JSON output (`--json`) has `"renamedFrom": "<old>"` and
`"idChanged": true`. When a package has several entries before or after
(launcher entries of their own, or two packages with one ID), no pairing is
certain, and they stay "removed" and "new app".

**What to do.** Choose one of these:

- Keep the old ID: `security.flatnix.apps.<name>.appId = "<old ID>";`.
  The app then gets that ID's directory, permission-store entries and, for
  a Flathub ID, that entry's permissions. For an ID that changed because a
  match was not confirmed, read the report's `CHECK` line first
  ([security-tradeoffs.md 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).
- Keep the new ID and copy the data. Close the app, then run
  `flatnix-migrate --from-app-id <old ID> <new ID>`. It prints the plan,
  asks, and copies everything in `~/.var/app/<old>` into
  `~/.var/app/<new>`. It never moves anything and never replaces a file
  without `--force`
  ([configuration.md](configuration.md#moving-existing-app-data)). Portal
  permissions (screenshots, location, background and others) are stored
  by app ID, and nothing copies them: grant them again when the app asks.
  When the data is where you want it, delete `~/.var/app/<old>` yourself.

**Evidence.** `launcher/src/permdiff.rs`
(`app_id_change_of_one_package_is_one_record`,
`app_id_change_needs_a_one_to_one_match`),
`scripts/tests/test_permissions_diff_action.py`
(`test_an_app_id_change_is_named_as_one`) and `migrate/tests/test_migrate.py`
(`FromAppId`).

## 4. Rolling back

An update of flatnix, of nixpkgs or of the database can break an app, or
change its sandbox in a way you do not want. Three ways back, from the
widest to the narrowest:

**The whole generation.** flatnix lives in your NixOS or Home Manager
generation like any other module, so the usual rollback restores the
previous wrappers, profiles and Spawn set-up together:

```sh
sudo nixos-rebuild switch --rollback   # NixOS: the previous system generation
home-manager generations               # Home Manager: list them, then run
/nix/store/<...>-home-manager-generation/activate   # the one to go back to
```

`switch --rollback` and a Home Manager `activate` print the permission
changes back (2.2), so you see what the rollback narrows or widens. On
NixOS you can also pick an older generation in the boot menu; booting it
does not compare it with the newer one, so nothing is printed.

**The flatnix input only.** To keep the rest of an update and go back to
the flatnix you had, return `flake.lock` to its previous state (for
example `git checkout HEAD~1 -- flake.lock` in your configuration's
repository), or pin the input to a known commit:

```sh
nix flake lock --override-input flatnix github:WitteShadovv/flatnix/<commit>
```

`inputs.flatnix.url` can also name a release tag (such as
`github:WitteShadovv/flatnix/v0.3.3`) or a release branch (such as
`github:WitteShadovv/flatnix/release-0.3.x`) instead of `main`
([`releasing.md`](releasing.md)).

**One app.** `security.flatnix.apps.<name>.enable = false` lets that one
package through unwrapped while everything else stays sandboxed. The app
then runs with your full user rights, as an `exclude` would
([configuration.md](configuration.md); what that leaves open is in
[security trade-offs: what stays
unsandboxed](security-tradeoffs/05-what-stays-unsandboxed.md)); turn the entry off again once the
problem is fixed. Before you do, the report and a launch with
`FLATNIX_DEBUG=1`
([troubleshooting.md](troubleshooting.md#when-an-app-misbehaves)) often
show a narrower fix, such as one permission in `apps.<name>.permissions`.

A rollback does not undo what an app did to its data. A data directory
moved to a new app ID (3.2) stays where it is; the symlink under the old
name keeps the old ID working. Data an app wrote in a newer format stays
in that format.
