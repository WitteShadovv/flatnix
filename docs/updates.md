# Updates and the Flathub database

This page shows what can change in your sandboxes when you update, and how
to review it. It matters most if you update unattended or pin the flatnix
input.

flatnix takes each app's default permissions from a snapshot of Flathub's
metadata in this repository (`db/`). When you update nixpkgs, flatnix or the
snapshot, an app's sandbox can change without you asking for it. Flatpak has
a "New permissions" prompt and end-of-life handling for this. flatnix does
the following:

1. The report shows how old the database is, and an old one gives a warning.
2. Activation and `flatnix-permissions-diff` show which sandboxes a new
   generation widens or narrows. You can also check against a baseline at
   evaluation time, or in your repository's pull requests.
3. Apps that Flathub marks end-of-life or renames get a notice, and the data
   of a renamed app in `~/.var/app` is moved.
4. You can go back when an update breaks something: the whole generation, the
   flatnix input or one app.

[`db/README.md`](../db/README.md#what-is-verified-and-what-is-not) describes
which checks the downloaded data itself goes through.

## 1. Database age

**What.** The report (`flatnix report`, or the build attribute
`system.build.flatnixReport`, Home Manager: `home.flatnixReport`) has a
line like this at the top, below the Spawn line:

```
Flathub database: generated 2026-12-14T23:18:11Z (4199 apps). 5 days older than 2026-12-19 (the date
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
build with. The nixpkgs flake records it in `lib.trivial.versionSuffix`
(`.YYYYMMDD.<rev>`). A nixpkgs that is not a flake gives no reference date.
The report then says "age unknown" and evaluation checks nothing.
`flatnix doctor` checks the age against the current date and uses the same
limit ([Troubleshooting](troubleshooting.md)).

**Risk.** A database that is much older than your apps no longer describes
them. Permissions that Flathub added after the snapshot are missing, for
example a new portal or device, so the app breaks. Permissions that Flathub
removed are still granted, so the sandbox is wider than Flathub's.

**Default and why.** 90 days. CI refreshes the database every week and a
reviewed pull request brings it into `development`. So a current flatnix is
rarely more than a few weeks behind. The default of 90 days leaves room for
pinned or slow-moving flatnix inputs. It still warns before the gap grows to a
whole nixpkgs release (six months).

**Who is affected.** Configurations that update nixpkgs but keep an old
flatnix input. If you update neither, nothing warns, because the apps are as
old as the database.

**How to choose.**

| setting | when |
|---|---|
| `databaseMaxAgeDays = 90;` (default) | most systems |
| `databaseMaxAgeDays = 30;` | you follow nixos-unstable closely and update flatnix with it |
| `databaseMaxAgeDays = null;` | you pin flatnix on purpose and review the database yourself |

**Recommended.** Keep the default and update the flatnix input together
with nixpkgs (`nix flake update`).

**Evidence.**

- `tests/flake-checks.nix` `eval-updates`: a database dated 2001 warns,
  `null` does not, and the current database does not warn with the nixpkgs it
  is tested with. The date arithmetic (`daysOf`, `dateOf` in
  `modules/updates.nix`) is tested against known dates.
- `lib/tests/test_mkprofile.py` `UpdateTrust.test_database_lines`: the
  report lines.
- `eval-no-impure-builtins` fails when a module or library file reads the
  clock, the environment or the evaluating system.

## 2. Permission changes between generations

### 2.1 The manifest

Every generation records the sandboxes it contains:

- NixOS: `/etc/flatnix/permissions.json`, in every generation
  `<system>/etc/flatnix/permissions.json` (for example
  `/nix/var/nix/profiles/system-42-link` or `./result`), and
  `system.build.flatnixPermissions`
- Home Manager: `<generation>/flatnix-permissions.json`, next to
  `home-files`

`flatnix-permissions-diff --write-manifest` writes it at build time from the
profiles of the generation's wrappers. It reads the wrappers of
`environment.systemPackages`, `users.users.*.packages` and `home.packages`,
both GUI apps and CLI sandboxes. For each app it records:

- the merged permissions and options that the launcher applies
- the base layer (`flathub`, `strict`, `empty`)
- the package name, and its `meta.sourceProvenance` when the package sets it
- for apps based on a Flathub entry, that entry's own permissions
  (`flathub`), which the baseline check (2.3) uses

It also lists the names of installed packages without a flatnix sandbox
(`unsandboxed`). These are excluded packages, wrappers that passed the
package through unwrapped (a build-time passthrough) and everything flatnix
does not wrap.

Store paths are replaced by `/nix/store/<path>`. They change on every update
and never widen a sandbox, because the store is world-readable. Building the
manifest needs no network and no import-from-derivation. It costs one small
derivation per generation.

The manifest is world-readable, like everything in `/etc`. It shows which
sandboxed apps are installed and their permissions, including those in
`users.users.<name>.packages`. Other local users can already see that in
`/etc/profiles/per-user/<name>` and the store.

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
  listed below.
- **Narrowed** is the opposite.
- **Not known**: a change flatnix cannot judge counts as widened. An example
  is an option that only a newer flatnix has. Its line ends with
  `(direction unknown, counted as widened)`.
- **Changed**: only environment variables, `systemdScope`, `notifyBlocked`,
  a CLI sandbox's shell or the base layer changed. A change of
  `meta.sourceProvenance` also counts here (`~ sourceProvenance: fromSource
  -> binaryNativeCode`). A package that drops the attribute shows `~
  sourceProvenance: fromSource -> (unset)`. Only `lib.sourceTypes` names are
  shown, and any other value is `(other)`. A baseline from an older flatnix
  without this field compares as before.
- **Sandbox removed** (`SANDBOX REMOVED`, `unsandboxed` in `--json`): an app
  lost its sandbox, but its package is still installed. It was added to
  `exclude`, an update made flatnix pass it through unwrapped, or flatnix
  stopped wrapping it. This is the widest change there is. It counts as
  widened for `--exit-code` and the GitHub Action (2.4), and these apps are
  listed first. The package is matched by its `pname` (`lib.getName`). If an
  older flatnix wrote the new manifest, it has no `unsandboxed` list and the
  app is only "removed".

Relaxing one of these options widens a sandbox:

- `x11` (`deny < wayland-preferred < flatpak`)
- `spawn` (`none < sandbox < all`)
- `landlock` and `waylandSecurityContext` (`require < auto < off`)
- `ioUring` (`deny < allow`)
- `network` (`no-lan < no-loopback <` unset), also `cli.<name>.networkMode`
- `audio` (`playback-only <` unset)
- `limits`, when one is raised or removed
- `ephemeral`, when it is turned off
- `extraEnvPassthrough`, when a variable is added
- `readOnlyRoot`, `runtimeOverrides`, `hostTheming`, `a11yBus`,
  `documentPortal`, `dconf`, `dynamicLauncher` and `userNamespaces`
  (`apps.<name>.allowUserNamespaces`)

For CLI sandboxes these widen:

- a bind added to `cli.binds`
- `nixStore` going from `closure` to `all`
- `sessionBus`, `nixDaemon`, `userNamespaces` or `inheritPath` turned on
- `nixDaemonTrust` going from `untrusted` to `inherit`
- `nixDaemonProxy` removed
- one home per project turned off
- another project directory, project mode or set of root markers

A path added to `project.readOnly` or `project.readOnlyIfPresent` narrows, and
so does removing the last root marker.

Added and removed apps are listed as such. An app that Flathub renamed
(section 3) is compared with its entry under the old ID. A version bump alone
is not a change. Nothing is printed when nothing changed, at boot, or on the
first activation of a generation that has a manifest. The comparison never
fails the activation.

The same comparison works for any two generations, or before you switch:

```sh
nixos-rebuild build && flatnix-permissions-diff /run/current-system ./result
flatnix-permissions-diff /nix/var/nix/profiles/system-41-link /nix/var/nix/profiles/system-42-link
flatnix-permissions-diff --json OLD NEW        # machine-readable
flatnix-permissions-diff --exit-code OLD NEW   # exit 1 if an app was added, widened or lost its sandbox
```

`flatnix-permissions-diff` is installed with `security.flatnix.enable`.

**Trade-off.** This is a notice. Flatpak asks "Proceed?", but a declarative
switch has no point at which to ask. To review before you switch, use
`dry-activate`, or `nixos-rebuild build` with `flatnix-permissions-diff`. To
make an unreviewed change fail the evaluation, use the baseline (2.3).

### 2.3 Baseline check at evaluation time (optional)

```nix
security.flatnix.permissionChanges = {
  baseline = ./flatnix-permissions.json;  # a copy of /etc/flatnix/permissions.json
  baselineCheck = "warn";                 # or "error"
};
```

At evaluation time flatnix looks at every app in the baseline whose base layer
is a Flathub entry. It compares the Flathub permissions recorded in the
baseline with the current database's entry for that app ID. The fields are
`context`, `sessionBus`, `systemBus`, `usb` and `policy`, after
`archOverrides`. It lists every app whose entry changed, was renamed
(`eolRebase`) or disappeared:

```
security.flatnix: the Flathub permissions of these apps differ from
`permissionChanges.baseline` (/nix/store/…-flatnix-permissions.json):
  org.gnome.Calculator: +shared=network
```

`baselineCheck = "error"` turns the warning into a failed assertion.

**What it covers and what it does not.** The check only reads the database
and your file. It works before anything is built, without network and without
import-from-derivation. A package's app ID is only known at build time, so
the check covers only the Flathub layer of the apps in the baseline. It does
not cover the changes below. Activation and `flatnix-permissions-diff` show
those.

- changes of your own `apps.*` settings
- a package that now resolves to another app ID
- newly installed apps
- changes of flatnix's own policy layers

**Who should use it.** Configurations that update flatnix unattended (CI,
auto-upgrade) and should stop at a Flathub permission change until someone
reviews it. Use `baselineCheck = "error"` for them. After the review, copy
`/etc/flatnix/permissions.json` of the new generation over the file.

**Default.** No baseline, so nothing is checked.

**New broad grants.** `broadGrantsCheck = "error"` is a narrower check that
also covers newly installed apps and those that now resolve to another ID. It
runs in the builder for every wrapped app, after the app ID is known. The
build fails when an app keeps a broad filesystem grant of its Flathub entry
(`home`, `host` and the like) that no `apps.<name>.acknowledgedBroadGrants`
lists. So an update that adds one stops before the new generation is built.
It checks no other kind of permission. See
[security-tradeoffs.md 4.2](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants).

**Evidence.**

- `tests/flake-checks.nix` `eval-updates`: a changed entry, a removed one, an
  unchanged one, a strict app that is not checked, and `error` mode.
- `permission-changes` builds two systems and diffs their manifests: one app
  widened, one narrowed, `--exit-code` and `--json`.
- `launcher/src/permdiff.rs` and `launcher/tests/permissions_diff_cli.rs`:
  classification, store-path normalisation, `archOverrides`, renamed apps,
  activation mode, and an app whose sandbox disappears while its package
  stays installed.
- `tests/eval/warnings.nix`: an excluded app is in the manifest's list of
  unsandboxed packages.

### 2.4 In pull requests to your configuration (GitHub Action, optional)

If your NixOS or Home Manager configuration is in a GitHub repository, the
action `WitteShadovv/flatnix/.github/actions/permissions-diff` shows which
sandboxes a pull request changes, before you switch. It builds the
permissions manifest (2.1) of each configuration you name at the pull
request's base and at its head. Then it runs `flatnix-permissions-diff
--json` on the two and writes the result to the job summary.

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

Pin every action in the job to a commit, this one and the third-party ones.
A tag can be moved. The inputs:

| Input | Default | Meaning |
|---|---|---|
| `configurations` | (required) | flake attributes, one per line: a manifest (`system.build.flatnixPermissions`, the cheapest), a NixOS system (`config.system.build.toplevel`) or a Home Manager generation (`activationPackage`) |
| `flake` | `.` | the flake's directory in the repository |
| `path` | `.` | where the repository is checked out |
| `base-ref` | the pull request's base | the commit to compare with. On `push` the default is the commit before. By default `actions/checkout` checks out GitHub's merge commit of the pull request. Then it is that commit's first parent, the base branch as it is now. |
| `baseline` | none | compare with this manifest file instead of building the base (below) |
| `fail-on-widen` | `false` | fail the job when an app is new, widened or lost its sandbox, as `--exit-code` |
| `tool` | flatnix-run, built from the action's own source | a flake attribute whose output has `bin/flatnix-permissions-diff` |
| `upload-report` | `false` | upload the report as an artifact, for the comment (below) |

The outputs are `widened` (`"true"` or `"false"`) and `report`, the path of
the JSON report. A configuration that does not build at the base or at the
head is reported as not compared and fails the job. One that the pull request
adds is such a case.

Base and head are built from the committed files of each commit
(`git archive`), so untracked files and submodules do not count. They are
built as `path:` flakes, so `self.rev`, `self.shortRev` and
`self.lastModified` are not those of a git flake. A configuration that reads
`self.rev` needs a fallback (`self.rev or "dirty"`), or it is reported as not
compared.

Use the action once per job. A second use in the same job overwrites the first
report. A second upload in the same run is refused, because the artifact name
is fixed. Name all configurations in one use instead (up to 100). The report
lists each of them.

Building a manifest builds the configuration's wrappers and their profiles.
Without a binary cache that holds them, that takes about as long as building
the configuration's apps. The manifest attribute builds less than the whole
system.

**A pull request runs its own code.** The job evaluates and builds the pull
request's Nix code, and on `pull_request` the pull request can also change
the workflow file itself. The report helps a reviewer see what an ordinary
change or a flake bump does to the sandboxes. It proves nothing about a pull
request whose author wants to hide a change, so read the diff of `apps.*`
settings as well.

Run the job on `pull_request` with `contents: read` and no secrets. Never use
`pull_request_target`, which would run the pull request's code with a write
token and the repository's secrets. See
[security-tradeoffs.md 4.16](security-tradeoffs/04-identity-permissions-and-data.md#416-permission-diffs-in-pull-requests-a-report-not-a-gate).

**A comment on the pull request (optional).** A `pull_request` job from a
fork has a read-only token and can't comment. To get a comment, set
`upload-report: "true"` and add a second workflow that runs after the first
one with a token that can comment. It never checks out the pull request:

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

The pull request's code wrote the report it downloads, so the comment action
treats the report as data:

- It checks the report's structure and size.
- The pull request number in it must name an open pull request of the
  repository whose head is the commit the first run tested.
- Every app ID, package name, change and configuration name is posted inside
  a code block, where Markdown, HTML and `@` mentions do nothing.

It keeps one comment per pull request and updates it. A report too long for a
comment is cut. The artifact keeps all of it for seven days.

**A team baseline.** A team can keep reviewed manifests in a shared
repository and compare every change with them instead of with the base build:

1. Commit a reviewed manifest, for example `flatnix/laptop.json`. Copy it
   from `/etc/flatnix/permissions.json` or from the `flatnixPermissions`
   build. Protect it with a `CODEOWNERS` entry for the reviewers.
2. Run the action with `baseline: flatnix/laptop.json` and
   `fail-on-widen: "true"`. The baseline is read at the base commit. A pull
   request that widens a sandbox and updates the baseline fails until the
   baseline change is reviewed and merged on its own.
3. Configurations can use the same file as `permissionChanges.baseline`
   (2.3). A flake update that changes a Flathub entry then also warns or
   fails at evaluation time on every machine.

With `baseline`, every listed configuration is compared with the same file.
List one configuration per baseline, or several that should have the same
sandboxes.

**Evidence.** `scripts/tests/test_permissions_diff_action.py` runs the
action's script on a throwaway repository with two commits and a stub `nix`,
and with the real `flatnix-permissions-diff` when it is built. It covers:

- configurations that widen, stay the same or do not build
- the baseline read at the base commit
- refused paths outside the repository
- the report's validation, the length limit, and that untrusted strings stay
  inside code blocks
- the comment script against a stub `gh`: posted, updated, and refused for a
  closed pull request, another commit, a report without a number or a
  malformed one

The workflow `.github/workflows/permissions-diff-action.yml` runs the action
itself on GitHub's runner against a two-commit fixture repository
(`tests/permissions-diff-action`) whose "configuration" is a manifest file.
It checks the outputs, the report, the job summary and `fail-on-widen`. It
does not build a real NixOS configuration. The `permission-changes` check
above covers the manifest of one.

## 3. End-of-life apps and renamed apps

Flathub marks an app end-of-life (`eol`, with a message) and sometimes points
the old ID's entry to another app (`eolRebase`). It uses `eolRebase` for a
rename of the same program, and also for an unmaintained app that points to its
successor. The database does not say which one it is, so flatnix decides from
the package's own IDs. These are its metainfo ID, launchables, `<provides>` and
`<replaces>` IDs and desktop file IDs.

- **The package matches the old ID.** It keeps the old ID, the old entry's
  permissions (no longer updated) and `~/.var/app/<old>`. It may still use the
  old ID in its own code (GApplication ID, MPRIS and other bus names). Those
  bus names would be refused under the new ID. A superseded app would also run
  with another program's permissions and data directory. The report notes the
  ID that Flathub points to.
- **The package matches the new ID and itself declares the old ID**. That can
  be `<replaces><id>org.example.Old</id></replaces>` in its metainfo or a
  desktop file under the old name. This is a rename. The app gets the new ID,
  and the profile records `match.eolRebasedFrom`, so its data moves (3.2).
  Settings in `apps."<old ID>"` still apply, with the exceptions in 3.3.
- **The package matches the new ID and does not declare the old one.** No
  data moves, because the old ID may belong to another program. Settings in
  `apps."<old ID>"` don't apply either, and the report has a `CHECK` if there
  are any.

An explicit `apps.<name>.appId` is always used as it is.

### 3.1 Notices in the report

```
    org.example.New                          method=desktop-id  source=flathub provenance=unknown
        NOTE: Flathub renamed org.example.Old to org.example.New (end-of-life rebase: <message>),
          data in ~/.var/app/org.example.Old moves to ~/.var/app/org.example.New at the first launch
    org.example.Old                          method=metainfo    source=flathub provenance=unknown
        NOTE: Flathub moved org.example.Old to org.example.New (end-of-life rebase). This package
          still uses org.example.Old, so it keeps org.example.Old, that entry's permissions and
          ~/.var/app/org.example.Old
        NOTE: end-of-life on Flathub: <message>. Its Flathub permissions are no longer updated
    org.example.Gone                         method=metainfo    source=flathub provenance=unknown
        NOTE: end-of-life on Flathub: <message>. Its Flathub permissions are no longer updated
```

`report.json` has the same data in each group's `eol`
(`{message, rebasedFrom, rebasedMessage, rebasedTo, unusedEntries}`).

### 3.2 Data migration

Without migration, an app that moves to its new ID would start with an empty
`~/.var/app/<new>` and its data would look lost. So when the profile records
`match.eolRebasedFrom` (a rename, section 3), `flatnix-run` does at launch
what Flatpak does (`launcher/src/run/appdata.rs`, after the `previous_ids`
handling in Flatpak's `common/flatpak-run.c`):

- When `~/.var/app/<new>` does not exist and `~/.var/app/<old>` does, it
  renames the old directory to the new name. It leaves a relative symlink
  `<old> -> <new>` in its place and prints one warning saying so.
- Every previous directory that exists is exposed read-write in the sandbox, as
  in Flatpak. Absolute paths that the app stored under the old name keep
  working.
- A failed migration is a warning, never a failed launch.
- An existing `~/.var/app/<new>` is never replaced. A symlink to the new
  name is never moved again.

**Deviation from Flatpak.** If the old ID is installed as a real Flatpak
(user or system installation), its directory is neither moved nor exposed.
Flatpak only migrates its own apps. Here the old directory can belong to an
installed Flatpak, whose data must stay its own. The same rule keeps an
unverified app ID from taking over an installed Flatpak's identity
(`architecture.md` §6.1).

**Risk.** The data moves. Backups or scripts that name `~/.var/app/<old>`
keep working through the symlink. Tools that do not follow symlinks see a
link instead of a directory.

**How to opt out for one app.** Pin the old ID:
`security.flatnix.apps.<name>.appId = "<old ID>";`. The app then keeps its
old ID and data and gets the old entry's (frozen) permissions. To undo a
migration, remove the symlink and rename the directory back, then pin the old
ID.

**Two packages of one app.** The launcher can't see which app IDs other
flatnix wrappers use, so the check for an installed Flatpak does not cover
them. Say one package keeps the old ID, because it ships it or you pinned it,
and another package is a rename to the new ID. The second one then moves the
first one's `~/.var/app/<old>` at its first launch if `~/.var/app/<new>` does
not exist yet. It also gets access to it, so both share one data directory.
Install one package per app. One list can't hold two packages with one app ID
([troubleshooting.md](troubleshooting.md#two-packages-with-one-app-id)). If
you need both, give the second an ID of its own that is neither the old nor
the new one.

**Evidence.**

- The unit tests in `launcher/src/run/appdata.rs` cover moving the directory,
  the relative symlink, an existing new directory and a dangling symlink to the
  new name. They also cover the most recent of several previous IDs, an
  installed Flatpak of the old ID, dry runs and invalid IDs.
- `lib/tests/test_mkprofile.py` `UpdateTrust` covers the report notices.
- `EolRebaseIdentity` in the same file covers the rename-or-keep rule against
  real database entries.

### 3.3 When an app's ID changes

An app's ID can also change without a Flathub rename. A flatnix update can
change how a package is matched, a database update can add or drop an entry,
or you set or remove `apps.<name>.appId`. The upgrade from 0.2 to 0.3 is one
case. Since 0.3.0 a match by the curated alias table needs a second signal of
the package. An app that only the alias matched then gets another ID, either
its own or `org.flatnix.<pname>`.

The launcher moves data only for a Flathub rename (3.2). After any other
change the app starts empty under `~/.var/app/<new>`. Its settings, logins
and portal permissions stay with the old ID, and `~/.var/app/<old>` is left
as it was.

**How you see it.** `flatnix-permissions-diff` and the summary that
activation prints (2.2) report such an app once, as an app ID change. This
happens when the only entry of a package goes away and the only new entry is
of the same package:

```
  org.flatnix.example (example-1.2 -> example-1.3, app ID changed from org.example.Example): changed
      ~ app ID: org.example.Example -> org.flatnix.example. Its data stays in ~/.var/app/org.example.Example, ...
```

The JSON output (`--json`) has `"renamedFrom": "<old>"` and `"idChanged":
true`. A package can have several entries before or after, with launcher
entries of their own or two packages with one ID. The pairing is not certain
then, and they stay "removed" and "new app".

**What to do.** Settings under the package name, `apps.<name>`, stay valid. So
do those under `org.flatnix.<pname>`, except `enable = false` and
`chromiumSandbox = "unsandboxed-app"`. A forgotten entry could otherwise take an
app out of the sandbox. Settings under any other old ID no longer apply, because
another app may have that ID now. Move them to the package name. For the data,
choose one of these:

- Keep the old ID: `security.flatnix.apps.<name>.appId = "<old ID>";`. The
  app then gets that ID's directory and permission-store entries, and for a
  Flathub ID that entry's permissions. If the ID changed because a match was
  not confirmed, read the report's `CHECK` line first
  ([security-tradeoffs.md 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).
- Keep the new ID and copy the data. Close the app, then run
  `flatnix-migrate --from-app-id <old ID> <new ID>`. It prints the plan, asks,
  and copies everything in `~/.var/app/<old>` into `~/.var/app/<new>`. It
  never moves anything and never replaces a file without `--force`
  ([configuration.md](configuration.md#moving-existing-app-data)). Delete
  `~/.var/app/<old>` yourself when the data is where you want it. Portal
  permissions (screenshots, location, background and others) are stored by
  app ID and are not copied. Grant them again when the app asks.

**Evidence.** `launcher/src/permdiff.rs`
(`app_id_change_of_one_package_is_one_record`,
`app_id_change_needs_a_one_to_one_match`),
`scripts/tests/test_permissions_diff_action.py`
(`test_an_app_id_change_is_named_as_one`) and `migrate/tests/test_migrate.py`
(`FromAppId`).

## 4. Rolling back

An update of flatnix, nixpkgs or the database can break an app, or change
its sandbox in a way you do not want. There are three ways back.

**The whole generation.** flatnix is part of your NixOS or Home Manager
generation. The usual rollback restores the previous wrappers, profiles and
Spawn set-up together:

```sh
sudo nixos-rebuild switch --rollback   # NixOS: the previous system generation
home-manager generations               # Home Manager: list them, then run
/nix/store/<...>-home-manager-generation/activate   # the one to go back to
```

`switch --rollback` and a Home Manager `activate` print the permission
changes back (2.2), so you see what the rollback narrows or widens. On NixOS
you can also pick an older generation in the boot menu. Booting it compares
nothing and prints nothing.

**The flatnix input only.** To keep the rest of an update, return `flake.lock`
to its previous state, for example with `git checkout HEAD~1 -- flake.lock` in
your configuration's repository. Or pin the input to a known commit:

```sh
nix flake lock --override-input flatnix github:WitteShadovv/flatnix/<commit>
```

`inputs.flatnix.url` can also name a release tag or a release branch instead
of `main` ([`releasing.md`](releasing.md)).

**One app.** `security.flatnix.apps.<name>.enable = false` lets that one
package through unwrapped while everything else stays sandboxed. The app then
runs with your full user rights, as with `exclude`
([configuration.md](configuration.md),
[what stays unsandboxed](security-tradeoffs/05-what-stays-unsandboxed.md)).
Turn the entry off again once the problem is fixed.

First look at the report and at a launch with `FLATNIX_DEBUG=1`
([troubleshooting.md](troubleshooting.md#when-an-app-misbehaves)). They often
show a narrower fix, such as one permission in `apps.<name>.permissions`.

A rollback does not undo what an app did to its data. A data directory moved to
a new app ID (3.2) stays where it is. The symlink under the old name keeps the
old ID working. Data an app wrote in a newer format stays in that format.
