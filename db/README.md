# Flathub database

This directory turns Flathub's published app metadata into JSON. flatnix
uses it to pick a bubblewrap sandbox profile for each nixpkgs GUI app.

## Source: the OSTree summary, not manifests

The scraper reads the built `metadata` key file of every app. Flatpak uses
the same file to compute the sandbox: `[Application]`, `[Context]`,
`[Session Bus Policy]`, `[System Bus Policy]`, `[Environment]`,
`[Extension ...]`, `[Extra Data]`, `[USB Devices]`, `[Policy ...]` and
`[X-DConf]`. It does not read the manifests. Manifests can be templated,
use `finish-args` that get rewritten, or inherit settings from base apps,
so they do not show what ships.

Flathub publishes this metadata in bulk inside its OSTree repository
summary:

| Request | Size | Content |
|---|---|---|
| `https://dl.flathub.org/repo/summary.idx` | about 10 KB | GVariant `(a{s(ayaaya{sv})}a{sv})`: one sha256 per subsummary (`x86_64`, `aarch64`, `verified-x86_64`, `floss-x86_64` and others) |
| `https://dl.flathub.org/repo/summaries/<sha256>.gz` | about 1.7 MB per arch | gzipped GVariant `(a(s(taya{sv}))a{sv})`. For each ref, the `a{sv}` holds `xa.data = (tts)` (installed size, download size, metadata key file), plus `eol`, `eolr` (eol-rebase) and `eds` (extra-data count and size) where they apply |
| `objects/.../<appstream2 commit>.commit`, then `.dirtree`, then `appstream.xml` `.filez` | about 12 MB | the AppStream catalogue, for desktop-file and metainfo IDs |

`flatpak remote-info --show-metadata` shows the same key file, read from
the app's commit object (its `xa.metadata`, the copy that gets installed)
instead of the summary. Flatpak refuses to install a commit whose
metadata differs from the summary's.

A full refresh takes about 10 HTTP requests and 18 MB, with no per-app
requests and no flathub.org API. The scrape takes about 8 seconds on a fast
link. Most of that is the 12 MB AppStream download, so it can take minutes
on a slow one. `--validate` adds `flatpak remote-info` calls for every
changed app: about three minutes for 600 app refs.

### What is verified, and what is not

- `summary.idx` is checked against its signature, as OSTree checks a
  summary. `summary.idx.sig` is a GVariant `a{sv}` whose `ostree.gpgsigs`
  entry holds detached OpenPGP signatures of `summary.idx`. `scrape.py`
  checks each one with `gpgv` against `flathub.gpg` alone: Flathub's key,
  pinned in this repository ([The signing key](#the-signing-key)). At least
  one signature must be good (`GOODSIG`: the key is neither expired nor
  revoked) and made by the primary key
  `6E5C 05D9 79C7 6DAF 93C0 8135 4184 DD4D 907A 7CAE` or one of its subkeys
  (`VALIDSIG`). A signature that does not match the data (`BADSIG`) fails
  the refresh even next to a good one. Signatures by other keys are ignored.
  Without a good signature nothing is written. `summary.idx` and its
  signature are two downloads, so a server or cache that changes them in
  between gives `BADSIG`. The pair is then downloaded again once, and a
  second `BADSIG` fails the refresh.
- A summary signed earlier than the one the checked-in database came from is
  refused, so a server that replays a summary older than that cannot roll
  permissions back. The meta file records the signing key and time
  (`signature`). A previous meta file without `signature` (one written
  before the scraper recorded it) has only its generation time
  (`generated`). A summary signed more than three days before that is
  refused. Without a previous meta file there is nothing to compare with,
  and an unreadable one fails the refresh.
- The check cannot tell the newest summary from any later one. OSTree
  summaries carry no expiry, so a server or network attacker can keep
  serving a validly signed summary from after the last refresh, and so hold
  back later changes such as a narrowed permission or a new end-of-life
  notice. The database then stays at that state. It does not go back.
- Each subsummary is checked against the sha256 that `summary.idx` lists
  for it. The per-app metadata, and so every permission in the database,
  is covered by the signature.
- The AppStream objects (`.commit`, `.dirtree`, `.filez`) are not
  checksummed. OSTree names its objects by their sha256, but `scrape.py`
  does not recompute it, so a changed object goes unnoticed. These objects
  feed only `desktop-id-index.json`, which maps a package's desktop and
  metainfo IDs to Flathub app IDs. They never change an entry's
  permissions, but a wrong mapping would give a package another app's
  entry: its permissions and its `~/.var/app` directory. The refresh pull
  request lists every changed mapping for a person to review.
- `--validate` reads every app that was added, or whose entry changed,
  since the checked-in database with `flatpak remote-info`, on each arch
  where it changed, plus a sample (15
  fixed and 20 random apps), and compares all fields
  ([Validation](#validation)). The throwaway installation adds Flathub
  with the pinned key, so Flatpak checks its reads against the same key.
  Flatpak reads each app's commit object rather than the summary's copy
  of its metadata, and parses it with its own code: the check finds
  parser errors and a summary whose copy differs from the commit.
- Nothing changes the checked-in files without review. The weekly job
  (`.github/workflows/db-update.yml`) opens a pull request into
  `development` that lists the apps whose permissions changed, the added
  and removed apps and the changed desktop-ID mappings, and a person
  merges it.

These risks remain:

- Flathub's signing key or its build infrastructure is compromised. The
  infrastructure signs whatever it publishes.
- An AppStream object is changed. Only TLS to `dl.flathub.org` and the
  review of the mappings protect against that. Checking the objects'
  checksums is still open (TODO.md, "Verify the AppStream objects").
- A CI runner or the repository is compromised and changes the pin itself,
  and the reviewer misses the change.

[`docs/updates.md`](../docs/updates.md) describes what flatnix shows when
the data changes: the database's age, and the permission changes between
generations.

### The signing key

`flathub.gpg` is the `GPGKey=` value of
<https://dl.flathub.org/repo/flathub.flatpakrepo>, base64-decoded: a binary
OpenPGP key, the form `gpgv --keyring` reads. `scrape.py` pins its primary
fingerprint as well (`FLATHUB_KEY_FINGERPRINT`), so the file and the
fingerprint have to change together.

```
pub   rsa4096 2017-06-16 [SC] [expires: 2027-06-14]
      6E5C 05D9 79C7 6DAF 93C0  8135 4184 DD4D 907A 7CAE
uid   Flathub Repo Signing Key <flathub@flathub.org>
sub   rsa4096 2017-06-16 [S] [expires: 2027-06-14]
      54A6 CDDD 8919 FB20 4200  D8AC 5627 02E9 E3ED 7EE8
```

The pinned copy expires on 2027-06-14. From then on the weekly refresh
fails (`EXPKEYSIG`, because `gpgv` checks the expiry against the current
time) and keeps the old database until the pin is updated with Flathub's
extended key, whether or not Flathub has extended it by then. A new
primary key, or a new signing subkey that the pinned file lacks, fails at
once (`NO_PUBKEY` and `ERRSIG`). Both failures are intended: a new key is
a decision a person makes. From 60 days before the pinned copy expires,
the weekly workflow's `pinned-key` job fails
(`scrape.py --check-key-expiry 60`) so the pin is updated in time. To
update the pin:

```sh
curl -sSf https://dl.flathub.org/repo/flathub.flatpakrepo \
  | sed -n 's/^GPGKey=//p' | base64 -d > db/flathub.gpg
gpg --show-keys --with-subkey-fingerprints db/flathub.gpg
```

1. Check the key against a source other than `dl.flathub.org`, for
   example the key of an existing Flathub remote
   (`gpg --show-keys /var/lib/flatpak/repo/flathub.trustedkeys.gpg`) or
   Flathub's announcement of the new key.
2. Same primary fingerprint (a new expiry date or subkey): commit the new
   `flathub.gpg`.
3. New primary key: also set `FLATHUB_KEY_FINGERPRINT` in `scrape.py` and
   update the fingerprint and key listing in this section, and refresh the
   real signature fixture:

   ```sh
   curl -sSf -o db/tests/fixtures/flathub-summary.idx https://dl.flathub.org/repo/summary.idx
   curl -sSf -o db/tests/fixtures/flathub-summary.idx.sig https://dl.flathub.org/repo/summary.idx.sig
   ```

4. Run `just unit-db` (`tests/test_provenance.py` checks that
   `flathub.gpg` holds exactly the pinned primary key and verifies the
   fixture with it), then say in the pull request how the key was checked.

### GVariant decoding

`gvariant.py` is a small GVariant decoder in pure Python (standard library
only), so the scraper needs neither the `ostree` CLI, libostree nor
PyGObject. It follows the GVariant serialisation spec (framing offsets,
alignment, variants, maybes) and is strict: every framing offset and
fixed-size child is bounds-checked, and malformed input raises
`GVariantError` where GLib would substitute default values. That includes a
string that is not valid UTF-8 or has a NUL before its end: GLib reads it as
an empty string, so decoding it with replacement characters would let
metadata Flatpak never sees grant permissions in the database. `scrape.py`
turns any such error into a non-zero exit without writing anything.

Flatpak and OSTree store some `guint64` values big-endian, such as the
`xa.data` sizes and `ot.ts`. The decoder ignores or byte-swaps them where
needed.

### The legacy summary

`--legacy-summary` reads the old 13 MB `/repo/summary` instead, using the
per-ref `xa.data` or the summary-level `xa.cache`. End-of-life data then
comes from the summary's `xa.sparse-cache`. It is a fallback in case
Flathub drops `summary.idx`, and gives identical entries for all apps,
including `eol`, `eolRebase` and `extraDataSize`.

It has two limits, both recorded in the meta file (`mode:
"legacy-summary"`, `arches: ["x86_64"]`, `missingFields: ["verified",
"floss"]`):

- The legacy summary lists only x86_64 refs. Asking for another `--arch`
  is an error.
- The verified and floss subsets exist only as subsummaries, so those
  flags are absent.

## Files

| File | Content |
|---|---|
| `flathub-permissions.json` | `{ "<appId>": entry }` for every stable app ref on x86_64 and aarch64. The canonical entry comes from x86_64, or from aarch64 for aarch64-only apps. About 4 MB, indent 1, sorted keys |
| `flathub-runtimes.json` | `{ "org.gnome.Platform/x86_64/49": {context?, sessionBus?, systemBus?, environment?} }` for every runtime an app references. Flatpak merges the runtime's metadata context under the app's. This matters mostly for `[Environment]`, for example `GST_PLUGIN_SYSTEM_PATH` and `XDG_DATA_DIRS` |
| `desktop-id-index.json` | maps desktop-file, metainfo and binary IDs to app IDs (from AppStream) |
| `flathub-permissions.meta.json` | generation time, source digests, counts and download statistics, kept separate so that the main file is a plain map from app ID to entry |
| `scrape.py` | the generator |
| `gvariant.py` | the GVariant decoder |
| `flathub.gpg` | Flathub's signing key, pinned ([The signing key](#the-signing-key)) |
| `update.sh` | the refresh script: stages, optionally checks, then swaps in the new files |
| `changes.py` | what changed between two databases: the refresh pull request's list (`summary`) and the app refs `update.sh --validate` checks (`targets`) |
| `tests/validate.py` | cross-checks apps against `flatpak remote-info` (in a throwaway `FLATPAK_USER_DIR`, with the pinned key) |
| `tests/check_glib.py` | cross-checks every app ref and runtime against GLib's own GVariant and GKeyFile parsers (PyGObject) |
| `tests/test_units.py` | offline: the GKeyFile reading against GLib on generated metadata (Unicode whitespace, line separators), the metadata groups, the desktop index, and a GVariant fuzz of the fixtures against GLib (PyGObject, with `--require-glib` in the flake check and `just unit-db`) |
| `tests/test_provenance.py` | offline (needs GnuPG): the summary signature check with throwaway keys (good, changed data, missing, another key, an expired key, an older summary, a subsummary the signed index does not list, a signature of another summary fetched again once) and with Flathub's real key and a real signature, the key expiry check, the change set, `update.sh --validate` with a stand-in scraper and validator, and `validate.py` with flatpak stubbed out (the pinned key, the `STALE` limit) |
| `tests/make_fixtures.py` | builds `tests/fixtures/` (a `summary.idx` and a subsummary of 20 real refs) with GLib.Variant |
| `default.nix` | `pkgs.callPackage ./db { }` gives a derivation with `passthru.permissions`, `runtimes`, `desktopIndex`, `lookup`, `appIdForDesktopId` and `update` |

### `flathub-permissions.json` entry schema (schemaVersion 2)

```jsonc
{
  "name": "org.gimp.GIMP",                    // [Application] name
  "runtime": "org.gnome.Platform/x86_64/51",  // id/arch/branch of the primary arch
  "sdk": "org.gnome.Sdk/x86_64/51",
  "command": "gimp",
  "base": "app/org.electronjs.Electron2.BaseApp/x86_64/25.08", // optional, [Application] base
  "tags": ["GTK+3", "stable"],                // optional
  "requiredFlatpak": ["1.12.0"],              // optional
  "applicationOther": { },                    // optional: any other [Application] key, verbatim
  "context": {                                // [Context]; keys present only if set
    "shared": ["ipc", "network"],
    "sockets": ["fallback-x11", "wayland"],   // may contain "!x11"-style negations verbatim
    "devices": ["all"],
    "features": ["devel", "bluetooth"],
    "filesystems": ["host", "xdg-config/GIMP:create", "/tmp", "~/.foo:ro"],
    "persistent": [".mozilla"],
    "unset-environment": ["GTK_MODULES"]
  },
  "sessionBus":  { "org.gtk.vfs.*": "talk", "org.mpris.MediaPlayer2.spotify": "own" },
  "systemBus":   { "org.freedesktop.UPower": "talk" },
  "environment": { "GTK_MODULES": "" },
  "extensions":  { "org.gimp.GIMP.Plugin": { "directory": "extensions", "version": "3", ... } }, // optional
  "extraData":   { "uri": "...", "size": "...", "checksum": "...", "name": "..." },             // optional: proprietary payload downloaded at install
  "extraDataSize": 150822912,                 // optional
  "usb":    { "enumerable-devices": ["all"] },// optional, [USB Devices]
  "policy": { "<subsystem>": { "<key>": ["..."] } }, // optional, [Policy ...]
  "dconf":  { "migrate-path": "/com/foo/" },  // optional, [X-DConf]
  "otherGroups": { },                         // optional: any unknown key file group, verbatim
  "eol": "This application is no longer maintained.", // optional
  "eolRebase": "app/org.new.Id/x86_64/stable",        // optional
  "verified": true,                           // in Flathub's verified-<arch> subsummary
  "floss": true,                              // in Flathub's floss-<arch> subsummary
  "arches": ["x86_64", "aarch64"],
  "commits": { "x86_64": "<ostree commit sha256>", "aarch64": "..." },
  "archOverrides": {                          // only if another arch has different metadata
    "aarch64": { "context": { ... } }         // top-level keys that differ (runtime/sdk compared with arch normalized);
  }                                           // a null value means "absent on that arch"
}
```

`context`, `sessionBus`, `systemBus` and `environment` are always present
and may be empty. Every other key is optional. `[Build]` is dropped.

List values are exactly what Flatpak's `g_key_file_get_string_list()`
returns: escapes (`\;`, `\s` and others) are resolved, items are not
whitespace-stripped, and empty items are kept. Only the empty tail after a
final `;` is dropped. This matters: `dev.hdos.HDOS` ships `persistent=;`,
which is `"persistent": [""]`, and Flatpak turns that into a bind mount of
`~/.var/app/<appId>` over the whole `$HOME`. Consumers must handle `""`
items the way Flatpak does instead of filtering them out. Scalar values
keep GKeyFile semantics too: leading whitespace is dropped, trailing
whitespace is kept.

The scraper reads the metadata exactly as `g_key_file_load_from_data`
does (in the C locale): lines end at `\n` only, and whitespace is ASCII
space, tab, form feed and carriage return, nothing else (a no-break space
is part of a key, a line separator part of a value). Metadata that GLib
refuses to load, or a value it cannot read (an unknown escape), is
refused: the app (or runtime) is left out of the database with a warning,
as Flatpak cannot use it either. `tests/check_glib.py` and
`tests/test_units.py` check this against GLib itself.

Changes in schema version 2:

- added `base` and `applicationOther`
- GLib-exact list semantics (version 1 stripped items and dropped empty
  ones)
- a new format for the desktop index's `conflicts` (below)

### `desktop-id-index.json`

```jsonc
{
  "byDesktopId":  { "gimp.desktop": "org.gimp.GIMP", "org.gimp.GIMP.desktop": "org.gimp.GIMP", ... },
  "byMetainfoId": { "org.gimp.GIMP": "org.gimp.GIMP", "app.lith.Lith.desktop": "app.lith.Lith", ... },
  "byBinary":     { "gimp-3.2": ["org.gimp.GIMP"], ... },
  "conflicts":    { "desktopId:gpodder.desktop":
                    { "candidates": ["org.gpodder.gpodder", "org.gpodder.gpodder-adaptive"], "resolvedTo": null } },
  "apps": { "<appid>": { "metainfoId", "type", "name", "summary", "desktopIds", "providesIds",
                         "binaries", "homepage", "license", "inFlathubPermissions" } }
}
```

- `byDesktopId` holds AppStream `<launchable type="desktop-id">` values,
  `<provides><id>` values ending in `.desktop` (often old upstream names
  such as `gimp.desktop`), and `<appId>.desktop`.
- `byMetainfoId` holds the component `<id>` and every `<provides><id>`.
- When several apps claim a key, the one app whose own ID the key derives
  from wins (`resolvedTo`). If there is no such single app, the key is left
  out of `byDesktopId` and `byMetainfoId`, so that a lookup never returns
  an arbitrary app, and is listed only in `conflicts` with
  `resolvedTo: null`. For example, 22 COSMIC apps all declare
  `com.system76.CosmicApplication`. `byBinary` keeps lists, so it can be
  ambiguous.
- About 750 apps in `flathub-permissions.json` have no AppStream entry, so
  they are absent from the index. Nearly all of them are end-of-life. The
  rest are BaseApp-like or tool refs.
  `meta.desktopIndex.dbAppsWithoutAppstream` has the current number.
- AppStream lists only the main launchable. Flatpak also exports secondary
  desktop files prefixed with the app ID, such as
  `org.libreoffice.LibreOffice.writer.desktop`. Resolve those by the
  longest dotted-prefix match against the app IDs, as `appIdForDesktopId`
  in `default.nix` does.
- Most nixpkgs desktop files use upstream names (`firefox.desktop`), which
  Flathub does not record. Matching nixpkgs packages to Flathub needs more
  signals, such as `apps.*.homepage`, `binaries`, `name`, or a curated
  alias table.

## Refresh

Run this in a writable checkout:

```sh
nix run .#flathub-db-update -- db              # scrape and swap in the new files
nix run .#flathub-db-update -- db --validate   # also cross-check every changed app and a sample against `flatpak remote-info`
```

Then review the diff, run `nix flake check`, and commit.
[What is verified, and what is not](#what-is-verified-and-what-is-not)
covers the trust in the download. Wrappers read the database at build time,
so a refresh rebuilds all wrappers. They are small. A weekly workflow
(`.github/workflows/db-update.yml`) runs the same command with `--validate`.
When an app or runtime changed, it tests the result with the full CI and
opens a pull request that lists the added, removed and changed apps and says
whether CI passed. A person still reviews and merges it: passing tests show
that the sandboxes still work, not that an app's new permissions are ones it
should get.

When a refresh widens the permissions of an app that `lib/data/aliases.json`
maps a nixpkgs package to, the reviewer either accepts the new grants or
withholds them for the nixpkgs build with revocations
(`--nofilesystem=`, `--no-talk-name=`, `--system-no-talk-name=`) in
`lib/data/nix-overrides.json`. The unit tests (`CuratedNixOverrides` in
`lib/tests/test_mkprofile.py`) check that every revocation there still
revokes a grant the database makes, so an entry goes stale visibly when a
later refresh drops the grant, and that the withheld grants stay out of
the merged profile. A user who wants a withheld grant adds it back in
`apps.<name>.permissions`, which comes after the nix-overrides layer.

`nix run .#flathub-db-update -- db [--validate] [--check-glib] [-- scrape args]`
must run from the root of a writable checkout. The first argument is the
database directory. The rest goes to `update.sh`. A failed refresh leaves
the checked-in files unchanged and exits non-zero.

The scripts can also be run directly:

```sh
./db/update.sh                          # scrape, then swap in the 4 JSON files
./db/update.sh --validate               # ... after checking every added or changed app, and 15 fixed and 20 random apps, with flatpak
./db/update.sh --validate --check-glib  # ... and every app against GLib (recommended for CI)
./db/update.sh -- --arch x86_64 --no-subsets --no-appstream   # minimal
python3 db/scrape.py --help
python3 -I -B db/tests/test_units.py   # with PyGObject for the GLib checks
python3 -I -B db/tests/test_provenance.py   # needs GnuPG
python3 db/changes.py targets db db/.staging.XXXXXX   # what --validate would check
```

`update.sh` needs `python3` and `gpgv`, and takes either from nixpkgs
(`nix shell`) when it is not on `PATH`. The `flathub-db-update` app brings
both.

### Failure handling

The refresh is safe to run unattended:

- `scrape.py` exits non-zero and writes nothing if the summary's
  signature is missing, does not verify (twice), is not by the pinned key
  or is older than the previous database's
  ([What is verified](#what-is-verified-and-what-is-not)), a requested arch has no
  subsummary, `--legacy-summary` is combined with a non-x86_64 `--arch`,
  any arch yields fewer than `--min-apps` apps (default 1000), or any
  download, checksum, GVariant or XML step fails.
- `scrape.py` stages all output as `*.tmp` and renames the files together
  at the end. `update.sh` scrapes into `db/.staging.*/`, runs the requested
  checks on the staged files, and only then moves them over the
  checked-in ones. Any failure leaves the old files untouched.
- `update.sh --validate` fails, and changes nothing, when more app refs were
  added or changed than `--validate-max` (default 2000, `0` for no limit). A
  normal week changes several hundred, mostly new commits. More than the
  limit points at a broken previous database or a long gap since the last
  refresh: check the previous database, then rerun with a higher
  `--validate-max`. `--validate-batch` (default 250) is the number of app
  refs per `validate.py` run.
- `--no-appstream` keeps the previous `desktop-id-index.json` and records
  that in the meta file (`desktopIndex.refreshed: false`, plus
  `fromGeneration` and `fromSource`).

### Validation

The validator runs only `flatpak remote-add --user`,
`flatpak remote-info --user` and `flatpak remote-ls --user`, with
`FLATPAK_USER_DIR` pointing at a fresh temporary directory, so it never
touches the real user or system installation. It adds `flathub` plus the
`flathub-verified` and `flathub-floss` subset remotes, from the URL and
with the pinned key (`--gpg-import=db/flathub.gpg`), not from
`flathub.flatpakrepo`, whose key would come over the same connection as the
data. A failed `flatpak remote-info` is retried twice.

`update.sh --validate` runs it on a fixed and a random sample, then on
every app ref that `changes.py targets` lists: each app added, or whose
entry changed, compared with the checked-in database. An app with any
changed field other than its commits (permissions, but also runtime,
extensions, end of life, subset membership, or what a changed scraper
reads) is checked on each of its arches, one whose commit alone changed
on the arches where it changed. Those runs pass `--allow-stale`: an app that
Flathub updated again between the scrape and the check shows another
commit and cannot be compared, so it is reported as `STALE` instead of
failing the refresh. More than a tenth of a run's apps (at least 4)
`STALE` fails it.

Flatpak prints metadata escaped for the terminal: a backslash as `\\`, and a
character that is neither graphic nor a space or newline as `\xHH`, `\uHHHH`
or `\UHHHHHHHH`. The validator undoes that first, so it compares the
metadata as stored. It parses it with `GLib.KeyFile` when PyGObject is
importable, and otherwise with configparser plus its own GKeyFile list
semantics, independent of `scrape.py`. It compares every entry field except
`extraDataSize`, which Flatpak does not show per ref. `tests/check_glib.py`
covers that field.

```sh
python3 db/tests/validate.py --flatpak-user-dir /tmp/fp --random 50
python3 db/tests/validate.py --arch aarch64 io.github.m64p.m64p dev.rdm.RDM
nix shell --impure --expr 'with (builtins.getFlake "nixpkgs").legacyPackages.${builtins.currentSystem}; python3.withPackages (p: [p.pygobject3])' \
  --command python3 -I -B db/tests/check_glib.py --db-dir db
```

## Checking the alias table

`lib/data/aliases.json` maps nixpkgs names (a pname, a desktop file, a
program in `bin/`) to Flathub app IDs. The builder takes such an ID when
a second signal of the package names the same app (a program name, the
package name, the homepage or one of its IDs), so a wrong entry still
gives a package that agrees with it another app's permissions and its
`~/.var/app` directory. `check_aliases.py` checks every entry:

- **flathub**: the target is on Flathub, is not end of life and was not
  renamed (`eolRebase`). The source is the OSTree summary, as for the
  scrape, or the checked-in database with `--flathub db`.
- **nixpkgs**: the key still names something at the `flake.lock`
  revision: a pname, or a desktop file or program that the packages of the
  same target ship. A `byPname` key `<pname>@<release line>`
  (`thunderbird@esr`) needs a package with that pname whose version ends
  with the release line (`153.9.0esr`). The sources are that release's `packages.json.br`
  (10.6 MB, SHA-256 checked), `store-paths.xz` (6 MB), the binary cache's
  `.ls` file lists of a few dozen store paths and `aliases.nix`, which
  explains removed and renamed attributes. `--nixpkgs nixos-26.11` adds
  the stable release and `--nixpkgs nixos-unstable` the current head of
  unstable, which the lock may trail by weeks. A key that an older release has and a newer one
  lacks is a warning: the package was removed or renamed. A key that only
  newer releases have is info: the package was added after the older
  release, and there the key matches nothing. When the release names do
  not tell which is newer, a key missing from one of them is a warning.
- **identity**: the packages with that pname, and the packages whose
  `mainProgram` is a `byBinary` key, are the Flathub app. The evidence is a
  homepage that shares a project name with the app's homepage or ID.
  For a `byBinary` key, the other packages whose `mainProgram` is that
  program are listed as a collision, for every release that has them and
  at the worst status of those releases, unless their file list shows that
  they do not install it. Only packages whose `mainProgram` is the key are
  looked at: a package that installs the program as a second binary is not
  found, although wrapping it would also match the key.
  Program names do not count: `zoom`, a Z-machine interpreter, and
  `zoom-us` both install `bin/zoom`. Neither do `kde`, `gnome`, `mozilla`
  and `freedesktop` alone, which every app of that project shares. A
  package whose homepage only repeats its name as a repository name
  (`github.com/posit-dev/ark`) does not count when another project with
  the same pname (`kdePackages.ark`) has evidence. A package whose homepage
  is that of another live app is an error: the entry points at the wrong
  app.

Unfree packages that Hydra does not build have no file lists. Their checks
are `skip` and do not change the exit status: 0 nothing to report, 1 an
error, 2 warnings only, 3 the check could not run. A failed download, a
Flathub summary with fewer than 1,000 apps, or a package list or
store-path list with fewer than 20,000 entries exits 3, so a format change
cannot pass as a clean report. So does a summary in which no app is end
of life.

```sh
just check-aliases                                   # nix run .#check-aliases
just check-aliases --nixpkgs locked --nixpkgs nixos-26.11 --nixpkgs nixos-unstable
just check-aliases --offline                         # no network, the last downloads
just check-aliases --format json                     # or markdown
just check-aliases --fix-renames                     # rewrite unambiguous renames
```

Downloads are cached in `$XDG_CACHE_HOME/flatnix/alias-check` (about 55 MB
per nixpkgs release, the last three kept). The first run after a
`flake.lock` change downloads about 20 MB and takes 25 to 45 seconds, most
of it parsing the 420 MB package list as a stream (under 250 MB of memory).
After that a run makes one conditional request for `summary.idx` and takes
about a second.

The check never edits a key. When a key's attribute now has another
pname, it suggests that pname and names the other packages that share
it, since a key matches all of them (`transmission_4-gtk`'s pname,
`transmission`, is also the daemon's). A key that is gone from one
release but that another checked release still has is a warning, and it
stays for that release. So check every supported release before you
remove a key: with one release alone the check cannot know that another
one needs it. `--fix-renames` only rewrites a target whose replacement
is live and is the only live app with that homepage. It leaves the rest,
such as a rename to Thunderbird ESR while Thunderbird itself shares the
homepage, to a person. The weekly database update runs the check with
`--flathub db --nixpkgs locked --nixpkgs nixos-26.11 --nixpkgs
nixos-unstable` and puts its report in the pull request, so a package
that disappears from or is renamed in current unstable shows there
before a `flake.lock` update picks it up. CI does not run the check: it
needs the network.

## How the flake uses the database

`flake.nix` builds the package and the refresh app from this directory:

```nix
# flake.nix
packages.${system}.flathub-db = pkgs.callPackage ./db { };
apps.${system}.flathub-db-update = {
  type = "app";
  program = "${self.packages.${system}.flathub-db.update}/bin/flathub-db-update";
};
```

The modules take it from the option `security.flatnix.database` (default
`flatnix.packages.${system}.flathub-db`), and the wrapper builder reads
the JSON files under `$out/share/flatnix/`. From Nix:

```nix
let db = pkgs.callPackage ./db { }; in
  db.lookup "org.mozilla.firefox"            # -> entry attrset or null
  db.appIdForDesktopId "gimp.desktop"        # -> "org.gimp.GIMP"
  db.runtimes.${entry.runtime}.environment or { }
```

Or read the JSON directly: `lib.importJSON ./db/flathub-permissions.json`.

## Limits

- Only the `stable` branch of the main Flathub remote is covered.
  Flathub-beta is a separate repository.
  `--repo https://dl.flathub.org/beta-repo/ --branch beta` should add it,
  but no test covers this. It is signed with its own key: pass it with
  `--keyring` and `--key-fingerprint`. Non-`stable` app branches (BaseApps
  such as `com.riverbankcomputing.PyQt.BaseApp`) are skipped.
- i386 and arm are not scraped. Pass `--arch` to add them.
- The entries are what Flathub ships. At run time Flatpak applies user and
  admin overrides (`flatpak override`) and permissions granted through
  portals on top, so this database is the default profile, not the
  effective one.
- `eol`, `eolRebase` and `extraDataSize` come from the primary arch only.
- The `commits` field and the `generated` timestamp change on every
  refresh, so diffs are noisy even when no permission changed.
- The `--legacy-summary` path covers x86_64 only and has no `verified` or
  `floss` flags ([The legacy summary](#the-legacy-summary)).
- `extraData` apps (about 160, such as Spotify, VS Code, Chrome, Slack and Zoom,
  but not Discord or Steam) download proprietary payloads at install time.
  flatnix can still use their permission profile for the nixpkgs build of
  the same app.
- One x86_64 app references the runtime `org.gnome.Platform/i386/3.32`,
  which is not in the x86_64 subsummary. `meta.missingRuntimes` lists such
  misses.

## Licensing

This data is derived from Flathub. It is the build output of the per-app
manifests in the `github.com/flathub/*` repositories, written by each
app's maintainers, plus the AppStream metainfo that upstream projects
ship. Those manifests are generally under permissive or free licences, but
no single licence covers the whole Flathub repository. AppStream metainfo
is usually CC0-1.0 or another permissive licence, as the metainfo
specification recommends.

flatnix redistributes only the factual permission and ID metadata, with no
binaries or artwork, and only to configure sandboxes. Keep the attribution
("Permission data derived from Flathub, https://flathub.org") wherever the
JSON is shipped, and refresh the data instead of editing it by hand.
"Flathub" is a trademark of its respective owners, and flatnix is not
affiliated with Flathub.
