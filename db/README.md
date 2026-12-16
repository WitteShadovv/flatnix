# flatnix Flathub permission database

This directory turns Flathub's published app metadata into JSON that flatnix
uses to pick a bubblewrap sandbox profile for each nixpkgs GUI app.

## Source: the OSTree summary, not manifests

We read the **built `metadata` keyfile** of every app, the file flatpak itself
uses when it computes the sandbox (`[Application]`, `[Context]`,
`[Session Bus Policy]`, `[System Bus Policy]`, `[Environment]`, `[Extension …]`,
`[Extra Data]`, `[USB Devices]`, `[Policy …]`, `[X-DConf]`). We do not read the
manifests. Manifests can be templated, use `finish-args` that get rewritten, or
inherit settings from base apps, so they do not tell you what ships.

Flathub publishes this metadata in bulk inside its OSTree repository summary:

| request | size | content |
|---|---|---|
| `https://dl.flathub.org/repo/summary.idx` | ~10 KB | GVariant `(a{s(ayaaya{sv})}a{sv})`: one sha256 per *subsummary* (`x86_64`, `aarch64`, `verified-x86_64`, `floss-x86_64`, …) |
| `https://dl.flathub.org/repo/summaries/<sha256>.gz` | ~1.7 MB per arch | gzip'd GVariant `(a(s(taya{sv}))a{sv})`. For each ref the `a{sv}` holds `xa.data = (tts)` (installed size, download size, **metadata keyfile**), plus `eol`, `eolr` (eol-rebase) and `eds` (extra-data count/size) where they apply |
| `objects/…/<appstream2 commit>.commit` → `.dirtree` → `appstream.xml` `.filez` | ~12 MB | the AppStream catalogue, used for desktop-file and metainfo IDs |

`flatpak remote-info --show-metadata` returns the same data: flatpak reads it
from the same `xa.data` cache. A full refresh takes about 10 HTTP requests and
18 MB. The scrape itself takes ~8 s on a fast link (most of it is the 12 MB
AppStream download, so it can take minutes on a slow one); `--validate` adds
~1 min of `flatpak remote-info` calls. You don't need thousands of per-app requests or
the flathub.org API.

### What is verified, and what is not

* Each subsummary is checked against the sha256 that `summary.idx` lists for
  it, so the per-app metadata is exactly as trustworthy as `summary.idx`.
* `summary.idx` itself is **not** verified against Flathub's GPG signature
  (`summary.idx.sig`). It is trusted because it comes from
  `https://dl.flathub.org` over TLS.
* The AppStream objects (`.commit`, `.dirtree`, `.filez`) are **not**
  checksummed. OSTree names its objects by their sha256, but `scrape.py` does
  not recompute it, so a changed object is not detected. Those objects feed only
  `desktop-id-index.json`, which maps a package's desktop and metainfo IDs to
  Flathub app IDs. They never change an entry's permissions, but a wrong
  mapping would give a package another app's entry: its permissions and its
  `~/.var/app` directory.
* `--validate` compares a sample (15 fixed and 20 random apps) with what
  `flatpak remote-info` reports. Flatpak verifies the remote's signature for
  its own reads, using the key in `flathub.flatpakrepo`, which is itself fetched
  over TLS. This is a spot check, not a verification of every entry.
* Nothing changes the checked-in files without review. The weekly job
  (`.github/workflows/db-update.yml`) proposes a pull request into
  `development` that lists the apps whose permissions changed. A person merges
  it.

The remaining risk is a compromised or impersonated `dl.flathub.org` TLS
endpoint, or a compromised CI runner, combined with a reviewer who misses the
change. Verifying the signature of `summary.idx` and the checksums of the
AppStream objects is planned (TODO.md, "Verify Flathub DB provenance").
Once you use the data, `docs/updates.md` describes what flatnix shows when it
changes: the database age, and the permission changes between generations.

GVariant decoding uses the small pure-python deserializer in `gvariant.py`
(stdlib only), so you don't need the `ostree` CLI, libostree or PyGObject. It
follows the GVariant serialization spec (framing offsets, alignment, variants,
maybes) and is *strict*: every framing offset and fixed-size child is
bounds-checked, and malformed input always raises `GVariantError` (where GLib
would silently substitute default values). `scrape.py` turns any such error
into a non-zero exit without writing anything. Flatpak/OSTree store some `guint64`s big-endian, such as the `xa.data`
sizes and `ot.ts`. Those are ignored or byte-swapped where needed.
`--legacy-summary` reads the old 13 MB `/repo/summary` instead, using per-ref
`xa.data` or the summary-level `xa.cache`. End-of-life data comes from the summary's
`xa.sparse-cache`. It is a fallback in case Flathub ever drops `summary.idx`,
and it has been checked to give identical entries (incl. `eol`, `eolRebase`,
`extraDataSize`) for all apps. It has two limits, both recorded in the meta file
(`mode: "legacy-summary"`, `arches: ["x86_64"]`,
`missingFields: ["verified", "floss"]`): the legacy summary only lists x86_64
refs (asking for another `--arch` is an error), and the verified/floss subsets
only exist as subsummaries, so those flags are absent.

## Files

| file | content |
|---|---|
| `flathub-permissions.json` | `{ "<appid>": entry }`: every **stable app ref** for x86_64 and aarch64. The canonical entry is from x86_64, or from aarch64 for aarch64-only apps. ~4 MB, indent=1, sorted keys |
| `flathub-runtimes.json` | `{ "org.gnome.Platform/x86_64/49": {context?, sessionBus?, systemBus?, environment?} }` for every runtime an app references. Flatpak merges the runtime's metadata context **under** the app's, which matters mostly for `[Environment]`, e.g. `GST_PLUGIN_SYSTEM_PATH` and `XDG_DATA_DIRS` |
| `desktop-id-index.json` | maps desktop-file, metainfo and binary IDs to app IDs (from AppStream) |
| `flathub-permissions.meta.json` | generation time, source digests, counts and download stats. It is kept separate so the main file is a pure `appid → entry` map |
| `scrape.py` | the generator |
| `gvariant.py` | minimal GVariant decoder |
| `update.sh` | refresh wrapper: stages, optionally checks, then swaps in the new files |
| `tests/validate.py` | cross-checks a sample against `flatpak remote-info` (throwaway `FLATPAK_USER_DIR`) |
| `tests/check_glib.py` | cross-checks **every** app ref and runtime against GLib's own GVariant/GKeyFile parsers (PyGObject) |
| `tests/test_units.py` | GKeyFile list/whitespace edge cases (checked against GLib when available) and a GVariant fuzz test |
| `default.nix` | `pkgs.callPackage ./db {}` → a derivation, with `passthru.permissions`, `runtimes`, `desktopIndex`, `lookup`, `appIdForDesktopId` and `update` |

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
  "policy": { "<subsystem>": { "<key>": ["..."] } }, // optional, [Policy …]
  "dconf":  { "migrate-path": "/com/foo/" },  // optional, [X-DConf]
  "otherGroups": { },                         // optional: any unknown keyfile group, verbatim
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

`context`, `sessionBus`, `systemBus` and `environment` are always present, and
may be empty. Every other key is optional. `[Build]` is dropped.

List values are exactly what flatpak's `g_key_file_get_string_list()` returns:
escapes (`\;`, `\s`, …) resolved, items **not** whitespace-stripped, and empty
items **kept** (only the empty tail after a final `;` is dropped). This matters:
e.g. `dev.hdos.HDOS` ships `persistent=;`, which is `"persistent": [""]`, and
flatpak turns that into a bind mount of `~/.var/app/<id>` over the whole
`$HOME`. Consumers must handle `""` items the way flatpak does rather than
filtering them out. Scalar values keep GKeyFile semantics too (leading
whitespace dropped, trailing whitespace kept).

Schema changes in v2: added `base` and `applicationOther`; GLib-exact list
semantics (v1 stripped items and dropped empty ones); the desktop index's
`conflicts` format changed (below).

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

* `byDesktopId` includes AppStream `<launchable type="desktop-id">`,
  `<provides><id>` values ending in `.desktop`, which are often the old upstream
  names such as `gimp.desktop`, and `<appid>.desktop`.
* `byMetainfoId` includes the component `<id>` and every `<provides><id>`.
* Conflicts: when several apps claim a key, the one app whose own ID the key is
  derived from wins (`resolvedTo`). If there is no such single app, the key is
  **left out** of `byDesktopId`/`byMetainfoId` (so a lookup never returns an
  arbitrary app) and only listed in `conflicts` with `resolvedTo: null`. For
  example, 22 COSMIC apps all declare `com.system76.CosmicApplication`.
  `byBinary` keeps lists, so it can be ambiguous by design.
* Coverage: ~750 apps in `flathub-permissions.json` have no AppStream entry
  (744 of them are end-of-life, the rest are BaseApp-like or tool refs), so
  they are absent from the index. `meta.desktopIndex.dbAppsWithoutAppstream`
  has the current number.
* AppStream only lists the *main* launchable. Flatpak also exports secondary
  desktop files prefixed with the app ID, e.g.
  `org.libreoffice.LibreOffice.writer.desktop`. Resolve those by longest
  dotted-prefix match against the app IDs. `default.nix`'s `appIdForDesktopId`
  does this.
* Most nixpkgs desktop files use upstream names (`firefox.desktop`), which
  Flathub does not record. Matching nixpkgs packages to Flathub needs extra
  heuristics, such as `apps.*.homepage`, `binaries`, `name`, or a hand-curated
  override table.

## Refresh

```sh
./db/update.sh                          # scrape, then swap in the 4 JSON files
./db/update.sh --validate               # ... after checking 15 fixed + 20 random apps with flatpak
./db/update.sh --validate --check-glib  # ... and every app against GLib (recommended for CI)
./db/update.sh -- --arch x86_64 --no-subsets --no-appstream   # minimal
python3 db/scrape.py --help
python3 -I -B db/tests/test_units.py
```

Failure handling (safe for unattended CI):

* `scrape.py` exits non-zero and writes **nothing** if a requested arch has no
  subsummary, `--legacy-summary` is combined with a non-x86_64 `--arch`, any
  arch yields fewer than `--min-apps` (default 1000) apps, or any download,
  checksum, GVariant or XML step fails.
* `scrape.py` stages all output as `*.tmp` and renames the files together at
  the very end. `update.sh` goes further: it scrapes into `db/.staging.*/`,
  runs the requested checks on the staged files, and only then moves them over
  the checked-in ones. Any failure leaves the old files untouched.
* `--no-appstream` keeps the previous `desktop-id-index.json` and records that
  in the meta file (`desktopIndex.refreshed: false`, plus `fromGeneration` and
  `fromSource`).

The validator only runs `flatpak remote-add --user`, `flatpak remote-info --user`
and `flatpak remote-ls --user` (it adds `flathub` plus the `flathub-verified` and
`flathub-floss` subset remotes), with `FLATPAK_USER_DIR` pointing at a fresh
temporary directory, so it never touches the real user or system installation.
It parses flatpak's output with GLib.KeyFile when PyGObject is importable, and
otherwise with configparser plus its own GKeyFile list semantics (independent of
`scrape.py`). It compares every entry field except `extraDataSize`, which
flatpak does not show per ref; `tests/check_glib.py` covers that field.

```sh
python3 db/tests/validate.py --flatpak-user-dir /tmp/fp --random 50
python3 db/tests/validate.py --arch aarch64 io.github.m64p.m64p dev.rdm.RDM
nix shell --impure --expr 'with (builtins.getFlake "nixpkgs").legacyPackages.${builtins.currentSystem}; python3.withPackages (p: [p.pygobject3])' \
  --command python3 -I -B db/tests/check_glib.py --db-dir db
```

## Wiring into the flake

```nix
# flake.nix (repo root, written elsewhere)
packages.${system}.flathub-db = pkgs.callPackage ./db { };
apps.${system}.flathub-db-update = {
  type = "app";
  program = "${(pkgs.callPackage ./db { }).update}/bin/flathub-db-update";
};
# consumers:
let db = pkgs.callPackage ./db { }; in
  db.lookup "org.mozilla.firefox"            # -> entry attrset or null
  db.appIdForDesktopId "gimp.desktop"        # -> "org.gimp.GIMP"
  db.runtimes.${entry.runtime}.environment or { }
```

Or read the JSON directly: `lib.importJSON ./db/flathub-permissions.json`.
`nix run .#flathub-db-update -- db [--validate] [--check-glib] [-- scrape args]`
must be run from the root of a writable checkout (the first argument is the db
directory, the rest goes to `update.sh`), so a scheduled CI job can refresh the
DB with `--validate --check-glib` and commit it; a failed refresh leaves the
checked-in files unchanged and exits non-zero.

## Known gaps and caveats

* Only the `stable` branch of the main Flathub remote is covered. Flathub-beta
  is a separate repo and could be added with `--repo
  https://dl.flathub.org/beta-repo/ --branch beta`, though this is untested.
  Non-`stable` app branches (BaseApps such as `com.riverbankcomputing.PyQt.BaseApp`)
  are skipped.
* i386 and arm are not scraped. Pass `--arch` to add them.
* The entries are what Flathub *ships*. Flatpak applies user and admin
  overrides (`flatpak override`) and portal-granted permissions on top at
  runtime, so this DB is the default profile, not the effective one.
* `eol`, `eolRebase` and `extraDataSize` are taken from the primary arch only.
* The `commits` field and the `generated` timestamp change on every refresh,
  so diffs are noisy even when no permission changed.
* The `--legacy-summary` path does not carry `eol` data, which there lives in
  `xa.sparse-cache`, and it covers x86_64 only.
* `extraData` apps (162, e.g. Spotify, VS Code, Chrome, Slack, Zoom; *not*
  Discord or Steam) download proprietary payloads at install time.
  flatnix can still use their permission profile for the nixpkgs build of the
  same app.
* One x86_64 app references the runtime `org.gnome.Platform/i386/3.32`, which is
  not in the x86_64 subsummary. Such misses are listed in
  `meta.missingRuntimes`.

## Licensing note

This data is derived from Flathub. It is the build output of the per-app
manifests in the `github.com/flathub/*` repositories, written by each app's
maintainers, plus the AppStream metainfo that upstream projects ship. Those
manifests are generally under permissive or free licenses, but there is no
single license over the whole Flathub repository. AppStream metainfo is usually
CC0-1.0 or another permissive license, as the metainfo spec recommends. We
redistribute only the factual permission and ID metadata, with no binaries or
artwork, and only to configure sandboxes. Keep the attribution ("Permission
data derived from Flathub, https://flathub.org") wherever the JSON is shipped,
and refresh it instead of editing it by hand. "Flathub" is a trademark of its
respective owners, and flatnix is not affiliated with Flathub.
