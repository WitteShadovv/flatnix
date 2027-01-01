# The app matrix

The app matrix tests whether the 1000 most installed Flathub apps start and
run under flatnix. It runs weekly on GitHub Actions against the locked
nixpkgs, with the top 300 and a quarter of the others (7.1). A daily run
tests the top 300 against the head of nixos-unstable (7.6). You can also run
it locally.

This page says what the matrix checks, which data it reads and writes, how
it runs and what a PASS means.
[`tests/apps/README.md`](../tests/apps/README.md) lists the files and how
to run them.

## 1. How it works

Each shard of the matrix boots one NixOS VM with the flatnix module and the
headless sway session of the VM tests (`tests/vm/common.nix`). The test
driver runs outside the Nix build sandbox. It builds each app's wrapper on
the host. The guest sees the wrapper at once through the shared
`/nix/store`. Apps run one at a time in that VM.

- Results are data, never a failed derivation. Each app gets one of the
  verdicts PASS, WARN, FAIL with a category, SKIP or ERROR (section 5.4).
- Every ERROR, and every FAIL whose cause can change between runs, runs once
  more in a freshly booted VM. An app that passes on retry is WARN `flaky`.
  A sandbox violation (FAIL `security`) is never retried.
- A FAIL in launch, window, alive or screenshot gets a control run of the
  same app without flatnix. It shows whether flatnix or the test environment
  caused the failure.
- A GC root holds everything the host side builds or runs until the run
  ends.
- The harness tests itself in normal CI with fixture apps built to get each
  verdict (`vm-app-matrix`, section 3.6).

### Why one VM per shard

Two other designs were measured:

- **One VM per app** builds and boots a NixOS system for every app. That is
  20 to 50 s of evaluation and build per VM on the runner, then the boot.
  The app list must be fixed at evaluation time, so a skip decided at run
  time needs a different set of derivations. Its results could be cached,
  but that rarely helps. A weekly run almost always has a new flatnix or
  nixpkgs revision, and a cached FAIL can hide a flaky app. The retry in a
  fresh boot gives the same isolation where it matters.
- **No VM**, with a headless session on the runner, is the fastest for one
  app. But it tests a different system: the runner's Ubuntu kernel with
  AppArmor, no user systemd manager and no NixOS module.
  `/run/opengl-driver`, `/etc/fonts` and `/etc/flatnix/host.json` have to be
  made by hand. On a developer's machine flatnix-run created a systemd scope
  in the developer's own user manager. Preventing that took an outer bwrap
  with six separate workarounds. All this saves only the 25 s boot.

| | one VM per app | no VM | one VM per shard |
|---|---|---|---|
| CI cost | 110–140 runner-minutes per run, about 45 s of VM overhead per app | 100–200 min, and disk must be freed on the runner | about 100 min, 10–15 GiB per shard of 89 GiB free |
| one app locally | evaluation and VM build per app, then boot | sway ready in under 1 s, evaluation about 28 s | evaluation, then a 25 s boot (48–66 s on a busy machine) |
| fidelity | the app in `systemPackages`, the real module, NixOS kernel | Ubuntu kernel, no module, no user systemd | the real module and wrap function, NixOS kernel. The app is not in the system profile. |
| robustness | nothing shared between apps | shared host session, runner-kernel quirks | shared VM, handled by teardown checks, health checks, reboots and the retry in a fresh boot |
| maintenance | 100 generated NixOS tests | a second session stack beside `common.nix` | one fixed image, one Python script, plain data files |

There is no mode without a VM, locally or in CI.

## 2. What a PASS means

The app starts with the profile a NixOS user would get and shows a window
that is not blank. It stays up for 10 s and its sandbox holds. The test
system has no GPU and no network access. Section 10 lists where it differs
from a user's.

## 3. Components

```
popular.json (generated) + apps.json (curated)
        │
        ▼  scripts/app-matrix plan        (one evaluation, cache queries, build gate)
   plan.json: per app test or skip(reason); shards
        │
        ▼  scripts/app-matrix run --shard K   (per shard, or --apps locally)
   on the host, two apps at a time: realise, wrap, checks P1 to P4
   nixos-test-driver of checks.<system>.vm-app-matrix
     --test-script (legacyPackages.<system>.appMatrix.script)
       boot once, start the session
       for each app: checks in the guest, out/<appId>/
       retry FAILs and ERRORs in a fresh boot
        │
        ▼  scripts/app-matrix report
   results.json, matrix.md, matrix.html, regressions against the baseline
```

### 3.1 The VM image: `tests/apps/vm.nix`

- The image has the flatnix module (`security.flatnix.enable = true`,
  defaults otherwise) and the session of `tests/vm/common.nix`. The X11
  policy is the default too, so X11 apps get what users get.
- These are added to the session:
  - PipeWire and WirePlumber with a null sink.
  - gnome-keyring with the `login` keyring unlocked as the default
    collection, as a desktop login leaves it. The Secret portal then answers
    instead of timing out, and storing a secret opens no prompt to create a
    keyring.
  - NetworkManager on the system bus.
  - A camera, which is a `v4l2loopback` device fed a test pattern.
    WirePlumber offers it as a PipeWire video source. Its camera monitors
    run without a logind seat, because the lingering test user has none.
  - The accessibility bus. Without it every GTK app asks for
    `org.a11y.Bus` on the session bus, which its proxy hides.
  - `grim` and `swaymsg` on the system path, the default fonts, the Adwaita
    and hicolor icon themes, and `hardware.graphics.enable` (Mesa llvmpipe
    and lavapipe).
  - sway starts Xwayland when an X11 client connects.
- The VM has 4096 MiB of memory and 4 cores. The session module's defaults
  are 2048 MiB and 2 cores. `virtualisation.graphics = false`, so QEMU never
  opens a window on the host.
- `/home`, `/tmp` and `/var` are on an 8 GiB disk
  (`virtualisation.diskSize`). The default of a NixOS test VM is 1 GiB. One
  browser or Electron app writes more than that to its cache and
  configuration, and every later app of the shard then ended in ERROR.
- The disk image is a sparse qcow2 and starts small. The guest's drive has
  no discard, so files the guest deletes do not shrink it. Within one boot
  (up to 20 apps) it can grow to the full 8 GiB in `--vm-dir` (section 4).
  The teardown keeps the guest's own free space (section 6, T), not the
  image's size.
- Core dumps are logged but not stored (`Storage=none`, `ProcessSizeMax=0`
  in `coredump.conf`). `coredumpctl` still lists every crash for check D2.
  No core of hundreds of MiB is written, and a dying app is not kept alive
  while its core is read.
- `environment.systemPackages` has no app. The image does not depend on the
  app list, so it changes only when flatnix or nixpkgs does.
- `checks.<system>.vm-app-matrix` is the image with the harness's self-test
  as its test script (3.6). It is in the `background` group of
  `tests/vm/ci-groups.json`. Normal CI builds it and pushes the image and
  driver to the `flatnix` Cachix cache, where the matrix gets them.
- `legacyPackages.<system>.appMatrix` has these attributes:
  - `driver`, the driver
  - `script`, the driver script that runs one job of the matrix
  - `flathubDb`, the Flathub database the wrappers are built with
  - `info`, the revisions, database date and names of flatnix's own packages
  - `wrap.<flathubId>`, the wrapped package of each app in `apps.json`. It
    uses the module's `security.flatnix.wrapPackage` of the image's
    configuration.
  - `plan.<flathubId>`, what the planner reads: the app's and the wrapper's
    `drvPath`, the app's output path as `appOutPath`, `pname`, `version`,
    `meta.mainProgram` and the outputs to install. It also has `meta.broken`,
    platform support and whether the licence is free. Each app is evaluated
    under `builtins.tryEval`. An error is SKIP `attr-error`.
  - `reportFor`, a function from Flathub IDs to the report
    (`system.build.flatnixReport`) of the image's configuration with only
    those apps as its packages. `scripts/app-matrix confinement` builds it
    (3.2). The machine it belongs to is never built.
- It is in `legacyPackages`, not `checks`, so that `nix flake check` and
  normal CI never evaluate all these apps.
- The test's own package set allows unfree packages, so that the matrix can
  wrap fetchable unfree apps. The image contains nothing unfree, and no
  module or library code changes.
- `legacyPackages.<system>.appMatrixNarrowed` is the same with the apps
  wrapped under `security.flatnix.strictness = "narrowed"`
  ([security-tradeoffs.md 4.14](security-tradeoffs/04-identity-permissions-and-data.md#414-narrowed-broad-grants-strictness--narrowed)).
  Its `wrap`, `plan`, `reportFor` and `info` (with
  `strictness = "narrowed"`) differ. The driver, its script and the image
  are those of `appMatrix`.

### 3.2 The host command: `scripts/app-matrix`

The command is Python with the standard library only
(`tests/apps/appmatrix/cli.py`). `--strictness narrowed`, before the
subcommand, takes the apps' wrappers and plan entries from
`appMatrixNarrowed` instead of `appMatrix` (3.1). The plan records it as
`strictness`, `run --plan` follows the plan, and the report's header names
it. CI uses the default, `flathub`. Subcommands:

- `update [--count 1000]` fetches the Flathub ranking and writes
  `tests/apps/popular.json`. It adds rows for new apps to
  `tests/apps/apps.json` with a proposed attribute (3.4). You run it by hand
  or with `just app-matrix-update`, and the result goes through a pull
  request. CI never tests an unreviewed list.
- `plan [--apps ID|attr,...] [--quarter week|1..4|none] [--shards N]
  [--allow-build none|repack|all] [--baseline DIR]` writes `plan.json` (5.3).
  Without `--apps` it takes the top 300 and the quarter (7.1). `plan --check` only checks
  the rules of `apps.json` that its schema can't express.
- `run (--shard K --plan plan.json | --apps ...) [--out DIR]` runs a shard:
  1. It builds the driver, its script and the database with `--out-link`.
  2. It realises and wraps the shard's apps on the host, two at a time
     (`--parallel`), and runs checks P1 to P4 on them. This happens before
     the VM boots, so the guest never looks up a store path the host has not
     finished.
  3. It starts the driver with the matrix's driver script and `-o DIR`. The
     job, meaning the apps with their commands and limits, is a JSON file
     named in `APP_MATRIX_JOB`.

  Its options:
  - `--budget-min` is the shard's time budget.
  - `--vm-lock` is a lock file shared with other VM runs.
  - `--min-free-gib` is the host memory left free besides the VM's 4 GiB.
  - `--gc-below-gib` collects garbage outside the run's own roots when the
    store's disk gets short.
  - `--vm-dir` (default `/var/tmp`, or `APP_MATRIX_VM_DIR`) is the directory on
    disk for the driver's state, removed after the run. The test driver would
    keep the guest's disk image under `XDG_RUNTIME_DIR`. On a desktop that is a
    tmpfs of a few GiB, too small for the guest's 8 GiB disk. The guest then
    gets I/O errors instead of a full disk.
  - `--keep` opens the driver's interactive shell instead. Run
    `test_script()` there. The VM stays up afterwards.
- `report --results DIR... [--plan plan.json] [--baseline results.json]
  [--expected tests/apps/expected.json [--strict-warn]] [--out DIR]
  [--fail-on regression|never] [--live]` merges and renders the results
  (section 8). An app the plan tested but no shard reported is ERROR. An app
  the plan skipped is SKIP with the plan's reason. `--expected` compares the
  run with the expected verdicts (8.3).
- `confinement [--apps ...] [--out DIR] [--doc FILE] [--parallel N]`
  measures what the apps' profiles grant under both strictness settings. It
  needs no VM. It builds each app's wrapper, reads the profile of the app's
  group and builds `reportFor` over the apps that were sandboxed. It counts
  network, filesystem grants, sockets, devices, bus names, withheld
  host-escape grants and the report's `CHECK` and `NOTE` lines. It writes
  `confinement.json` and `confinement.md` to `--out`. With `--doc` it
  replaces the generated part of that file
  ([`confinement.md`](confinement.md), `just confinement`).
- `tested-apps [--out FILE] [--check]` renders
  [`tested-apps.md`](tested-apps.md) from `expected.json`, `popular.json`
  and `apps.json`. Each app gets a plain verdict and its warnings in plain
  words (`tests/apps/appmatrix/testedapps.py`). It needs no Nix and no VM.
  `--check` fails when the page differs, and `just hygiene` runs it. A
  verdict changed in `expected.json` therefore changes the page in the same
  pull request (`just tested-apps`). A warning kind without plain words in
  `testedapps.py` is an error.

An `--out-link` under the run directory holds every store path the host side
runs or hands to the guest until the run ends. Otherwise a concurrent
`nix store gc` would delete paths in use.

### 3.3 The driver script: `tests/apps/matrix.py`

The script runs in the driver's Python with `tests/vm/helpers.py` loaded the
same way the VM tests load it. It imports the `appmatrix` package
(`tests/apps/appmatrix/`, standard library only, unit-tested). One app at a
time runs in the guest. Section 6 has the per-app steps. The guest side of
the sandbox check is `tests/apps/appcheck.py`. It runs as root in the guest
and reads `/proc` of the app's processes.

The host-side checks of a wrapper (P1 to P4) need no VM. They read only the
wrapper's files and run flatnix's own tools on them
(`flatnix-run --check-profile`, `flatnix-permissions-diff`).

### 3.4 App list and mapping

Each Flathub ID is resolved in this order:

1. its curated row in `apps.json`
2. the reverse of `lib/data/aliases.json` `byPname` (about 60 of the 100)
3. candidate names from the ID's last component (lower case, CamelCase to
   kebab case, `_` to `-`), accepted if `nix eval` finds a derivation of
   that name

An unresolved ID gets a curated row. That is an attribute under another name
(`gnome-calculator`, `kdePackages.kdenlive`, `vscodium`, `protonup-qt`,
`gnome-extension-manager`, `orca-slicer`) or a skip with a reason. A guessed
attribute is only a proposal. Check P3 (section 6) compares the app ID of the
built wrapper with the Flathub ID. A wrong guess is FAIL `mapping` and never a
wrong PASS. Minecraft, for example, matched `minecraft-server`.

The matched app ID is not known at evaluation time. `flatnix-mkprofile` decides
it while building the wrapper. It uses the package's metainfo, desktop IDs,
program names and the alias table (`lib/mkprofile` `appid.py`). Only an
`apps.<name>.appId` override is in the wrapper's
`passthru.flatnixSpec.appIdOverride` before the build. P3 therefore runs after
the wrapper is built. The planner can predict the match of an alias row from
`lib/data/aliases.json`, but the built profile decides.

### 3.5 Product code

The matrix changes no product code, and no product code names an app. Every
per-app fact is in `tests/apps/apps.json`. Electron and Chromium apps get a
longer window timeout when their wrapper uses zypak, not because of their
names.

### 3.6 The self-test: `vm-app-matrix`

The image's test script runs the matrix's own functions on fixture apps
(`tests/apps/fixtures/amfixture.py`, a small Python GTK 4 app). Each is
wrapped with the module's wrap function and expected to get one verdict. The
fixtures are matched to a Flathub entry as real packages are. Each ships
`<id>.metainfo.xml` and `<id>.desktop`, and its program has the entry's
command name, which corroborates the ID.

| fixture | Flathub entry | expected |
|---|---|---|
| `good`: a GTK 4 window with content | `org.gnome.Calculator` (Wayland) | PASS, `shell: xdg_shell`, no warning |
| `x11`: the same | `com.daidouji.oneko` (X11 only) | PASS, `shell: xwayland`. The sandbox is found through the app's scope, not the window's PID. |
| `noisy`: prints `Gtk-CRITICAL` and a Python traceback, works | Calculator | WARN `stderr` (`gtk-critical`, `python-traceback`) |
| `dbus`: calls a session bus name its proxy hides, and the DynamicLauncher portal | Calculator | WARN `dbus-denials` for `org.freedesktop.portal.Desktop`. Flatpak's proxy allows every portal interface, and flatnix's refuses DynamicLauncher by default. `org.flatnix.HostSecret` is listed as a denial Flatpak makes too. |
| `dbusparity`: only the call to the hidden name | Calculator | PASS, with `org.flatnix.HostSecret` in `dbusDenials` (`flatpak: refuses`) |
| `crash`: maps a window, then SIGSEGV after 3 s | Calculator | FAIL `crashed`, cause `environment`, also on its retry in a fresh boot (2 attempts) |
| `exit`: exits 1 before mapping | Calculator | FAIL `launch`, cause `environment` |
| `nowindow`: runs, never maps a window | Calculator | FAIL `window`, cause `environment` |
| `blank`: maps a single-colour window | Calculator | FAIL `blank`, cause `environment` |
| `dialog`: maps only an error message box with the app_id `zenity` | Calculator | FAIL `window`, cause `environment`. A message box is not the app's window. |
| `x11only`: insists on X11, which a Wayland app's profile does not grant | Calculator | FAIL `launch`, cause `flatnix` |
| `bigdata`: writes 1.25 GiB to its cache, then as `good` | Calculator | PASS. This is more than a test VM's default disk. The fixtures after it start on a reset home. |

wlroots sometimes never pairs a mapped X11 window with its Wayland surface,
so sway has no view of it. This happens in about 1 of 100 starts, and
[`vm-electron`](../tests/vm/README.md#vm-electron) tolerates it too. The
harness recognises it by a viewable X window in `_NET_CLIENT_LIST_STACKING`
that is missing from `_NET_CLIENT_LIST`. A fixture whose run or control run
ends that way runs once more, and that second run alone must give the
expected verdict. Nothing else runs again, except `crash`, whose retry is
part of its test.

After the fixtures, the self-test makes two more checks:

- It boots the VM, writes a file to `/var`, reboots and checks that the file
  is gone, because every boot starts on a new disk.
- It boots the image once more and checks what a desktop provides. The
  Secret Service's default collection exists and is unlocked. NetworkManager
  answers on the system bus. `/dev/video0` opens for the user and shows up
  in PipeWire as a `Video/Source` node. A missing piece fails the self-test.

The parts that need no VM have unit tests in `tests/apps/test_appmatrix.py`
(`just unit-apps`). These cover signatures, the proxy log parser, the Flathub
comparison, the build gate and shard packing. They also cover verdicts, the
comparison with a baseline and the JSON schemas. Their inputs are recorded from
real runs: `nix build --dry-run` for the wrappers of spotify, steam, discord,
thunderbird and bambu-studio, an xdg-dbus-proxy log and
`flatnix-permissions-diff --json`.

## 4. Files

```
tests/apps/
  README.md            the files, how to run the self-test and the unit tests
  popular.json         generated Flathub snapshot (source, date, ranks, installs)
  apps.json            curated: attribute, mapping, skip and why, hints and why
  expected.json        curated: the expected verdict per app, and why for each FAIL and SKIP
  *.schema.json        JSON Schemas of popular.json, apps.json, expected.json, plan.json, result.json
  signatures.json      generic stderr patterns (toolkit level, never one app's)
  vm.nix               the image, checks.*.vm-app-matrix, legacyPackages.*.appMatrix
  matrix.py            driver script: per-app steps, retries, self-test
  appcheck.py          guest side of the sandbox check
  appmatrix/           the host-side and pure parts (standard library only)
  fixtures/            the self-test's fixture app
  testdata/            recorded inputs of the unit tests, schema examples
  test_appmatrix.py    unit tests
scripts/app-matrix     update | plan | run | report | confinement | tested-apps
.github/workflows/app-matrix.yml           weekly, locked nixpkgs; also called by:
.github/workflows/app-matrix-unstable.yml  daily, nixos-unstable, expected verdicts
justfile               unit-apps, app-test, app-matrix, app-matrix-update
```

## 5. Data formats

Each file below has a JSON Schema in `tests/apps/`. All but `expected.json`
have an example in `tests/apps/testdata/examples/`. `just json-lint` checks
both.

### 5.1 `popular.json` (generated)

```json
{
  "schemaVersion": 1,
  "source": "https://flathub.org/api/v2/collection/popular",
  "docs": "https://flathub.org/api/v2/openapi.json",
  "sortedBy": "installs_last_month (installs in the previous 30 days)",
  "fetchedAt": "2026-12-17T14:14:00Z",
  "totalHits": 3410,
  "count": 100,
  "apps": [
    {"rank": 1, "appId": "org.mozilla.firefox", "name": "Firefox",
     "installsLastMonth": 203335, "isFreeLicense": true,
     "type": "desktop-application", "runtime": "org.freedesktop.Platform/x86_64/25.08"}
  ]
}
```

The list is fetched as `?page=1&per_page=100`, with one page for every 100 of
`--count` (default 1000). It is Flathub's ranking as it is, console apps included.
Wine, for example, is skipped with a reason and not replaced.
`/api/v2/popular/last-month` returns 404 and is not used.
`/api/v2/stats/{app_id}` can cross-check a single app.

### 5.2 `apps.json` (curated)

The file is keyed by Flathub ID, with one row per app in `popular.json`.
Rows for apps that left the list stay for one update with
`"dropped": true`, so the comparison stays readable.

```json
{
  "schemaVersion": 1,
  "apps": {
    "org.mozilla.firefox":   {"attr": "firefox", "mapping": "alias"},
    "org.gnome.Calculator":  {"attr": "gnome-calculator", "mapping": "curated",
                              "why": "the nixpkgs name differs from the ID's last component"},
    "com.spotify.Client":    {"attr": "spotify", "mapping": "alias", "unfree": true},
    "org.vinegarhq.Sober":   {"skip": "not-in-nixpkgs", "why": "no nixpkgs package"},
    "org.winehq.Wine":       {"skip": "no-window", "why": "a console application on Flathub"},
    "com.valvesoftware.Steam": {"attr": "steam", "mapping": "alias", "unfree": true,
                              "hints": {"windowTimeout": 120},
                              "why": "its bootstrap unpacks a runtime before the first window"}
  }
}
```

- `mapping`: `curated`, `alias` or `guess`. The report lists `guess` rows
  until a person changes them to `curated`.
- `unfree: true` lets the test wrap this unfree attribute. Without it an
  unfree attribute is SKIP `unfree-policy`.
- `skip`: `not-in-nixpkgs`, `unfree-not-fetchable`, `needs-hardware`,
  `needs-account`, `needs-network`, `no-window`, `not-on-platform`.
- `hints` (all optional): `windowTimeout` (seconds, at most 180),
  `aliveSeconds`, `args` (appended to `Exec=`), `desktopId` (which exported
  entry to launch), `memoryMiB` (the VM's memory for this app's retry boot).
- `why` is required with `skip`, with `hints` and with
  `mapping: curated`. Unknown keys and skip reasons are not allowed. Every
  row's key is in `popular.json` or the row is `dropped`.
  `scripts/app-matrix plan --check` checks what the schema can't.

The planner and the run decide some skips themselves: `attr-error`,
`broken`, `unfree-policy`, `not-in-binary-cache`, `build-budget-exceeded`
(7.3) and `not-sandboxed`. Nobody writes these by hand.

An app is `not-sandboxed` when flatnix leaves it as it is. Either the
module's wrap function returns the package unchanged, or the wrapper build
passes it through. The first is one of flatnix's builtin excludes
(`lib/data/excludes.json`, with that file's reason). The second has the
reason flatnix-mkprofile logs, such as no desktop entry. Such an app runs
without a sandbox on a user's system too, so there is nothing of flatnix to
test. The report lists it with the reason.

### 5.3 `plan.json` (one per run)

```json
{
  "schemaVersion": 1,
  "flatnix": "33b1cd5", "nixpkgs": "a349d4b3…",
  "allowBuild": "repack",
  "apps": [
    {"appId": "com.spotify.Client", "rank": 9, "attr": "spotify", "action": "test",
     "wrapperDrv": "/nix/store/…-spotify-1.2.95.453.g0eeebbed.drv", "outPath": "/nix/store/…",
     "downloadBytes": 12478054, "toBuild": ["spotify-1.2.95.453.g0eeebbed"],
     "runtime": "org.freedesktop.Platform", "estimateS": 45},
    {"appId": "com.bambulab.BambuStudio", "rank": 40, "attr": "bambu-studio", "action": "skip",
     "skip": "not-in-binary-cache", "reason": "would build wxwidgets-3.1.7"}
  ],
  "shards": [{"index": 1, "apps": ["com.spotify.Client", "…"]}]
}
```

A plan made with `--strictness narrowed` also has
`"strictness": "narrowed"`. A default plan has no `strictness`. A plan with a
quarter of the apps below the top 300 has its number as `quarter`.

### 5.4 `result.json` (one per app, `out/<appId>/result.json`)

```json
{
  "schemaVersion": 1,
  "appId": "org.gnome.Loupe", "attr": "loupe", "rank": 31, "installsLastMonth": 41000,
  "mapping": "alias", "version": "51.0",
  "status": "pass", "category": null, "reasons": [], "cause": null,
  "attempts": 1, "flaky": false,
  "times": {"realiseS": 1.2, "wrapS": 4.1, "launchToWindowMs": 2600, "guestS": 24.0, "totalS": 29.3},
  "window": {"shell": "xdg_shell", "appId": "org.gnome.Loupe", "class": null, "title": "Image Viewer"},
  "aliveS": 10,
  "screenshot": "shot.png", "thumbnail": "thumb.jpg",
  "pixels": {"distinctColours": 1830, "dominantShare": 0.62, "blank": false},
  "profile": {"appId": "org.gnome.Loupe", "source": "flathub", "method": "metainfo",
              "checkProfile": "ok",
              "diffVsFlathub": {"wider": [], "narrower": ["- sockets=x11 (now sockets=fallback-x11)"], "other": []}},
  "sandbox": {"flatpakInfo": "ok", "seccomp": "2", "seccompFilters": "1", "noNewPrivs": "1",
              "capEff": "0000000000000000",
              "namespaces": {"user": "own", "mnt": "own", "pid": "own", "net": "shared"},
              "home": {"canariesVisible": []},
              "dbus": {"address": "unix:path=/run/flatpak/bus", "proxy": true, "realBusHidden": true}},
  "warnings": [],
  "dbusDenials": [],
  "coredumps": [],
  "logs": {"stdout": "stdout.log", "stderr": "stderr.log"},
  "env": {"flatnix": "33b1cd5", "nixpkgs": "a349d4b3", "flathubDb": "2026-12-14", "shard": 3}
}
```

- `status`: `pass`, `warn`, `fail`, `skip` or `error`.
- `category` with `fail`: the first step that failed, one of `mapping`,
  `profile`, `build`, `launch`, `window`, `crashed`, `blank`, `security`.
  With `skip` it is the skip reason. With `error` it is `infra`.
- `cause` with `fail`, from the control run. `flatnix` means the app passes
  the same steps without flatnix. `environment` means it fails too.
  `unknown` means that no control run was possible, or that the control runs
  of the two attempts disagree. A FAIL `build` has no control run. There
  `environment` means that nixpkgs cannot build the package itself, and
  `flatnix` that the wrapper does not build. A FAIL `profile` is always
  `flatnix`, and a FAIL `mapping` has no cause.
- `warnings[].kind`: `stderr`, `dbus-denials`, `coredump`, `oom`,
  `wider-than-flathub`, `broad-grant`, `outside-sandbox`,
  `sandbox-unverified`, `flaky`, `unclean-teardown`, `old-app-id`,
  `foreign-window`, `message-box`. `dbus-denials` counts only the denials
  Flatpak's proxy would not make.
- `dbusDenials[]`: `{dest, member, verdict, count, flatpak}`. `verdict` is
  `denied` or `hidden`, as the proxy logged it. `flatpak` is `refuses`,
  `allows` or `unknown` (6, D3).
- Logs are capped at 256 KiB each, with head and tail kept. The merged
  `results.json` is `{schemaVersion, run: {the plan's header, the
  popular.json source and fetchedAt, start and end, counts per status},
  apps: [result, ...]}`.

### 5.5 `expected.json` (curated)

This file has the verdict each app is expected to get, taken from a recorded
full run. `source` is the run and its date.
[`tested-apps.md`](tested-apps.md) has the verdicts in plain words with the
cause of each failure. The weekly baseline (7.4) is whatever the last good run
saw. This file is the reviewed record and does not change when a run goes
red. The example shows the format, not today's verdicts.

```json
{
  "schemaVersion": 1,
  "source": {"run": "https://github.com/…/actions/runs/…", "date": "2026-12-18"},
  "apps": {
    "org.gnome.Calculator": {"verdict": "pass"},
    "org.mozilla.firefox": {"verdict": "warn", "warnings": ["dbus-denials"]},
    "org.ppsspp.PPSSPP": {"verdict": "fail", "detail": "launch", "category": "known-issue",
                          "link": "docs/security-tradeoffs/02-display.md",
                          "why": "the default X11 policy (wayland-preferred) …"},
    "org.gnome.Snapshot": {"verdict": "fail", "detail": "blank", "category": "environment",
                           "why": "the test VM has no camera …"},
    "org.fcitx.Fcitx5": {"verdict": "skip", "detail": "no-window", "category": "not-flatnix",
                         "why": "an input method daemon …"}
  }
}
```

- `verdict`: `pass`, `warn`, `fail` or `skip`. It is never `error`, because
  that is the infrastructure and not the app.
- `detail`: with `fail` the failing step (result.json `category`), with
  `skip` the skip reason.
- `category`, required with `fail` and `skip`, with a short `why`:
  - `not-flatnix`: the app or its nixpkgs package, without flatnix too.
    Examples are a broken package, no nixpkgs package or no window of its
    own.
  - `environment`: the test VM or CI lacks what the app needs, such as a
    camera, a Steam installation or a binary cache entry.
  - `known-issue`: flatnix's behaviour, a bug or a documented default. The
    required `link` points to the issue or the document that records it.
- `warnings` with `warn`: the warning kinds and signatures the recorded
  run saw, in the words of the report's warnings column.
- `flaky` with `pass` or `warn`: `{"why": …, "link": …}`. The app is known
  to fail now and then, with or without flatnix. `link` is the evidence, an
  issue or a file of this repository with an anchor. A worse verdict of such
  an app is listed as known flaky with that evidence. It fails neither the
  comparison with this file (8.3) nor with the baseline (8.2). A sandbox
  violation, or the app no longer sandboxed, still does. Mark an app only
  with evidence that it fails without flatnix too, as for
  [RetroArch](#retroarch).

`scripts/app-matrix plan --check` (and `just json-lint`) checks that every
entry is an app of `popular.json` and each known issue has a link. Each
`detail` must be a known failing step or skip reason. An app without an entry
is new: no result of it is known yet (8.3). A pull request that changes a verdict
updates the entry in the same change. That can be a fix that turns a FAIL into
a PASS, or a new known issue. A new app gets its entry after its first run.

## 6. Per-app checks

The steps run in this order. The first FAIL stops the steps that need a
running app, but the diagnostics are still collected. The status is
`fail` if any step failed, else `warn` if any step warned, else `pass`.

**Host side**

- **G gate** (the plan job, 7.3): SKIP `not-in-binary-cache`,
  `unfree-policy`, `attr-error` or `broken`.
- **B1 realise** the app's closure (`nix build --out-link`, 10 min,
  `fallback = false`). A substitution error is ERROR `infra` and is
  retried. A repack that the gate allowed is built here. If that takes over
  10 min it is SKIP `build-budget-exceeded`.
- **B2 wrap**: build `appMatrix.wrap.<id>`. The wrapper always builds
  locally (`allowSubstitutes = false`). A failure or more than 5 min is FAIL
  `build`.
- **P1 profile present**: the wrapper has
  `nix-support/flatnix-manifest.json` with a wrapped group and that group's
  profile. If not, FAIL `profile`. The group is the one with the row's app
  ID, else one that kept an ID Flathub renamed to the row's ID, else the
  first.
- **P2 check-profile**: `flatnix-run --check-profile` on the profile. A
  failure is FAIL `profile`.
- **P3 mapping**: the profile's app ID is the row's Flathub ID and
  `match.source` is `flathub`. Otherwise FAIL `mapping`, with the reason
  `matched <id> via <method> (source <source>)`. Then either the row in
  `apps.json` is wrong or flatnix lacks an alias. The report marks rows that
  are guesses. There is one exception. A package may still ship the ID that
  Flathub renamed to the row's ID. It keeps that old ID and the old entry's
  permissions in flatnix ([`updates.md`](updates.md) section 3). That is WARN
  `old-app-id`, and the app is tested under the ID it runs with
  (`/.flatpak-info`, the Flathub comparison).
- **P4 Flathub comparison**, with flatnix's own tool:
  - `flatnix-permissions-diff --write-manifest` writes the manifest a NixOS
    system would get for the wrapper. It has the merged permissions and, for
    an app matched on Flathub, its raw Flathub permissions with the entry's
    arch overrides applied.
  - `flatnix-permissions-diff --json OLD NEW` then compares an entry with
    the Flathub permissions (OLD) with the wrapper's entry (NEW). It labels
    each change `widen`, `narrow` or `other`, recorded as `wider`,
    `narrower` and `other`.
  - Any wider permission is WARN `wider-than-flathub`. Narrower ones are
    information.
  - The tool compares sets, so the X11 policy's change of `x11` into
    `fallback-x11` would read as one socket added and one taken away. The
    harness counts that pair as narrower.
  - Under `--strictness narrowed`, the wrapper's manifest records which
    filesystems replace a revoked broad grant (`narrowing`). They count as
    narrower too, since they lie inside that grant.
  - The build withholds `devices=all` for an app ID it could not confirm (the
    manifest's `identityWithheld`, [security-tradeoffs.md
    4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).
    The GPU (`devices=dri`) in its place also counts as narrower.

**Guest side** (user `alice`, the session of `start_session()`)

- **L launch**: plant the home canaries `~/.ssh/id_canary`,
  `~/Documents/canary.txt` and `~/canary-top`, then start the app.
  - The command is the `Exec=` of the wrapper's desktop entry named after the
    app ID. Without one it is that of `hints.desktopId`, else of the group's
    first entry with `Exec=`. Field codes, `@@` markers and `--file-forwarding`
    are removed. Without an entry it is `bin/<meta.mainProgram>`. `hints.args`
    are added.
  - It starts with `systemd-run --user --unit=am-<n> --property=Type=exec`,
    stdout and stderr to files, and `FLATNIX_LOG_DBUS=session,system,a11y`.
    The clock starts here.
  - If the unit exits before a window, that is FAIL `launch` with the last
    240 characters of stderr. The app's final error line then survives the
    report's 300-character cut.
  - flatnix-run's own lines after a failed start are left out: its guess at
    the cause and the path of its log. The guess quotes messages such as
    `cannot open display` that the app may never have printed, and it hid
    the app's own error. The notice of a first start is left out too,
    because every launch in the matrix creates `~/.var/app/<id>`.
- **W window**: `get_tree` over sway's IPC every 0.5 s.
  - The first view that was not there before the launch counts, if a process
    of the launch drew it. One app runs at a time, so the session has no
    other views. For a Wayland view, sway's PID of its client must be in the
    launch's unit or in one of flatnix's `app-flatnix-*.scope` units.
  - A view of another program, such as a keyring prompt the app asked for,
    is WARN `foreign-window` and never taken for the app's window.
  - Xwayland views are not checked. Their PID is what the X client claims,
    from inside the sandbox's PID namespace.
  - A view drawn by a generic message-box program is not the app's window
    either. An error dialog such as "the installation directory could not be
    found" does not show that the app runs. These programs are zenity, yad,
    kdialog, xmessage and the others in `signatures.json` `dialogPrograms`.
    They are matched by Wayland `app_id`, its last dotted part, or X11
    `class`. The step goes on waiting for the app's own window. If none
    comes, the FAIL reason quotes the message box and the screenshot shows
    it. If one comes, the message box is WARN `message-box`.
  - The timeout is 60 s, 90 s when the wrapper uses zypak, or
    `hints.windowTimeout`. No view is FAIL `window`.
  - Recorded: `shell` (`xdg_shell` or `xwayland`), the `app_id` or X11
    `class`, the title and `launchToWindowMs`.
- **A alive**: after `aliveSeconds` (default 10) the unit still runs and
  one of its views is still mapped. Otherwise FAIL `crashed`, with the
  exit status.
- **X sandbox**, read from outside through `/proc/<pid>` of every process
  in the unit's cgroup and in the app's flatnix scopes
  (`app-flatnix-<appId>-*.scope`). The scope identifies the app, not the
  window's PID. An X11 window reports a PID from inside the sandbox's PID
  namespace, and apps re-exec or fork. Any violation is FAIL `security`:
  - X1 `/.flatpak-info` `[Application] name=` is the profile's app ID in
    every sandboxed process.
  - X2 `/proc/<pid>/status` of every sandboxed process has `Seccomp: 2`,
    `Seccomp_filters` at least 1, `NoNewPrivs: 1` and `CapEff` zero.
  - X3 the user, mount and PID namespaces differ from sway's. The network
    namespace differs whenever the profile lacks `--share=network`.
  - X4 each canary is visible under `/proc/<pid>/root/home/alice` only if
    a filesystem grant of the profile covers it (`home`, `host`,
    `xdg-documents`, a matching path). Visible without a grant is FAIL.
    Visible through a grant is WARN `broad-grant`.
  - X5 the session bus address in the process's environment names a socket that
    is not the inode of the real `/run/user/1000/bus`. An `xdg-dbus-proxy` runs
    in the app's cgroup.
  - X6 the Wayland socket inside the sandbox is a security-context socket
    of flatnix, not sway's own socket. An app that uses only X11 has no such
    check.
  - X5 and X6 read `DBUS_SESSION_BUS_ADDRESS` and `WAYLAND_DISPLAY` from
    `/proc/<pid>/environ`. Chromium and Electron write their process title
    over that area. For them the sockets at the standard paths in the
    process's root are checked instead (`/run/flatpak/bus`,
    `$XDG_RUNTIME_DIR/bus`, `$XDG_RUNTIME_DIR/wayland-*`), recorded as
    `guessed` in `sandbox.dbus` and `sandbox.wayland`. If that fails,
    another process of the app is read. When no process gives either,
    `sandbox.unverified` lists `dbus` or `wayland` and the result is WARN
    `sandbox-unverified`, never a plain PASS.
  - If appcheck.py can't stat the host's own bus or Wayland socket
    (`hostBus`, `hostWayland`), X5 and X6 have nothing to compare with. The
    app is then an ERROR (`infra`).
  - It is a FAIL if the process that drew the app's Wayland view runs outside
    the sandbox. The program does not matter. sway has its PID from the socket.
  - It is a FAIL if a process of the app's own package runs outside the
    sandbox. Any other unsandboxed process in the cgroup is WARN
    `outside-sandbox`, except flatnix's own: flatnix-run, bwrap, and
    flatnix-spawn, the host side of the Spawn portal.
  - Zombies are not counted, nor is a process that exits while it is read.
    The kernel drops the `/proc/<pid>/exe` and `/proc/<pid>/root` links on
    exit, and root can read both for a live process. A process whose links
    both fail has therefore exited. A zombie thread-group leader with live
    threads is judged by a live thread's links, so a live process outside
    the sandbox is never skipped.
- **S screenshot**: `grim -g <view rect>` gives the pixel statistics of the
  view's content. It is blank with fewer than 8 colours. It is also blank when
  one colour covers more than 99 % and there are fewer than 95 colours, as with
  a spinner on an empty window. A new document or a timer covers as little of
  its window but has more shades. Up to 3 tries 2 s apart. Still blank is FAIL
  `blank`. `grim` also saves the output as PNG and a quarter-size JPEG
  thumbnail, so the report job needs no image tools.
- **D diagnostics** (WARN, never FAIL):
  - D1 compares stdout and stderr with `signatures.json`:
    - Python tracebacks, Rust panics, Java exceptions and C++
      `terminate called`
    - `Gtk-CRITICAL`, `GLib-CRITICAL`, `GLib-GObject-CRITICAL` and
      `GLib-GIO-CRITICAL`
    - Qt platform plugin and fatal errors
    - segmentation faults and core dumps
    - Chromium `FATAL:` and `GPU process isn't usable`
    - missing shared libraries, no display and Wayland protocol errors
    - lines starting `bwrap:` or `flatnix-run:`, also with the app ID
      (`flatnix-run[<id>]:`)
    - SDL failing to initialise

    flatnix-run's failed-start lines and its notice of a first start are not
    scanned (see L above). When no window appeared, the FAIL reason also
    quotes the context signatures: no display, `bwrap:`, `flatnix-run:` and
    SDL. It quotes at most 100 characters of them, and only those the stderr
    tail does not already show. They come before that tail, so the app's
    last error line still ends the reason.
  - D2 `coredumpctl --json=short` since the launch.
  - D3 the proxy log: the app's messages that the proxy's filter dropped,
    grouped by destination, member and verdict, with counts (section 11
    has the log's format). Each message is compared with the rules
    Flatpak's proxy would get for the same app (`flatpak` in
    `dbusDenials`, `tests/apps/appmatrix/flatpakbus.py`):
    - `refuses`: Flatpak's proxy would drop it too. This is no warning. The
      report lists these calls for information (8.1).
    - `allows`: Flatpak's proxy would let it through, and the app gets WARN
      `dbus-denials`. Here flatnix is narrower than Flatpak, by design or by
      mistake. By design are the DynamicLauncher portal, Spawn access `none`
      and the host-escape names.
    - `unknown`: the log lacks what the verdict depends on. This is a call to a
      unique name (`:1.42`) or a bus method whose verdict depends on its
      argument (`RequestName`, `AddMatch`, `StartServiceByName`, ...). It can
      also be a message without a destination or an app without Flathub
      permissions. Counted as `allows`.

    Flatpak's rules have three parts:
    - The app's Flathub bus policy, as `flatnix-permissions-diff` reads it
      for check P4 (`sessionBus`, `systemBus`, the architecture's overrides
      applied). Flatpak takes no bus policy from the runtime.
    - The rules Flatpak gives every app
      (`lib/data/flatpak-proxy-rules.json`): `--own=<appId>.*`, its MPRIS
      names, `--call=org.freedesktop.portal.*=*` and the accessibility bus's
      `--call` rules.
    - xdg-dbus-proxy's handling of calls to the bus itself.

    A message is matched as xdg-dbus-proxy matches it. The highest policy of
    the names that cover the destination decides. `own` and `talk` allow every
    call. A `--call` rule allows the interface, member and object path it
    names. The log does not say which bus a line belongs to. A message counts
    as refused only when none of Flatpak's buses would allow it.
    `sockets=session-bus` or `system-bus` in the Flathub entry means no proxy
    and allows everything. The Flathub database does not record an app's
    accessibility bus policy (`[Accessibility Bus Policy]`), so a call that
    only such a grant would allow counts as refused. The comparison changes
    only the verdict of the matrix, never what an app may do.
  - D4 the kernel log's out-of-memory kills.
- **T teardown**: `swaymsg kill` on the app's views, then stop the unit and
  the flatnix scopes (SIGTERM, SIGKILL after 5 s).
  - The guest's free disk space is checked first. With less than 256 MiB left
    on the filesystem of `/home`, `/tmp` or `/var`, the result is ERROR
    `guest-disk-full`. A note says so when the app's output has `No space left
    on device`. The VM reboots before the next app.
  - A FAIL already recorded stays a FAIL, with `guest-disk-full` as one more
    reason and no control run (`cause` unknown). A sandbox violation stands
    even when the app then fills the disk. Another FAIL is retried in a
    fresh boot anyway. A full disk during the control run also keeps the
    sandboxed run's FAIL and makes `cause` unknown.
  - Then alice's home is reset. It has the XDG directories every desktop user
    has, such as `~/.config`, because some programs do not create them. Every
    path down to three levels that the session did not have when it started is
    deleted: `~/.var/app/<id>`,
    `~/.cache/<name>`, `~/.config/<name>`, `~/.local/share/<name>` and the
    canaries. This covers a control run's files outside `~/.var/app` too.
    Also deleted are alice's files in `/tmp` and `/var/tmp`, the logs and
    screenshots already copied to the host, and stored core dumps. The same
    reset runs before the app and between its run and its control run.
  - The health check wants no window and no process with a `/.flatpak-info`
    left, sway answering and the user manager running. A failed check is
    WARN `unclean-teardown` and reboots the VM before the next app
    (`machine.crash()`, boot, session, about 25 s on the runner). The VM
    also reboots every 20 apps.
  - Every boot starts on a new, empty disk image, because the driver deletes
    the previous one. A reboot after a failure never inherits a full disk.
  - A harness step that fails with `No space left on device`, such as
    planting the canaries, is ERROR `guest-disk-full` as well, not
    `harness: ...`. It is retried like every other ERROR. When the report's
    gate fails on too many ERRORs, it says how many came from a full disk.
- **C control run** (only after a FAIL in `launch`, `window`, `crashed` or
  `blank`): the same L, W, A and S steps in the same session. It uses the app's
  own command from after flatnix-run's `--`. For an FHS app that command is a
  launcher's init script, which only runs inside the FHS root flatnix builds.
  The control run then starts the package's own bubblewrap script, the
  launcher's `path` in the `launchers.json` next to that script. It sets
  `cause`:
  - `flatnix` when the control run passes
  - `environment` when it fails too
  - `unknown` when its command can't be found or run at all outside flatnix
    (exit status 126 or 127). It is also `unknown` when the compositor never
    showed the X11 window it mapped (3.6)

**Retries.** At the end of a shard, FAILs and ERRORs run once more in a
freshly booted VM. Passing on retry is WARN `flaky`, and the first attempt
is kept in `firstAttempt`. These are not retried:

- FAIL `mapping`, `profile` and `build`, which are deterministic for a given
  build.
- FAIL `security`. One sandbox violation is enough, and a retry that happens
  to pass would hide it from the report's gate.
- ERROR from an exhausted shard time budget.

When both attempts fail and only one of the two control runs passes, the app
also fails now and then without flatnix. Then `cause` is `unknown`.
`hints.memoryMiB` applies to the retry boot. QEMU takes the last `-m`, so
`QEMU_OPTS` raises the memory of that boot only.

## 7. CI

### 7.1 Workflow: `.github/workflows/app-matrix.yml`

```yaml
on:
  schedule:
    - cron: "17 2 * * 0"        # Sunday; away from ci.yml (daily 04:23) and db-update (Mon 05:37)
  workflow_dispatch:
    inputs:
      apps:        {description: "Flathub IDs or attrs, comma-separated; empty = all", default: ""}
      quarter:     {type: choice, options: [week, 1, 2, 3, 4, none], default: week}
      shards:      {default: "16"}
      allow-build: {type: choice, options: [repack, none, all], default: repack}
      fail-on:     {type: choice, options: [regression, never], default: regression}
      nixpkgs:     {type: choice, options: [lock, nixos-unstable], default: lock}
      expected:    {type: boolean, default: false}   # the scheduled run always compares
  workflow_call:                 # app-matrix-unstable.yml (7.6): shards, max-parallel, quarter, nixpkgs, expected, history
  pull_request:
    types: [labeled]             # adding the app-matrix label runs it once; add it again to rerun
permissions: {contents: read, actions: read}
concurrency: {group: "app-matrix-${{ github.ref }}", cancel-in-progress: true}   # another label: a group of its own
jobs:
  plan:    # if: not a pull request, or the label is app-matrix; timeout-minutes: 30
  shard:   # needs: plan; matrix from the plan's output; fail-fast: false; timeout-minutes: 75
  report:  # needs: [plan, shard]; if: always(); timeout-minutes: 15
```

Actions are pinned by SHA as in `ci.yml`, and actionlint and zizmor check
the file. GitHub starts scheduled workflows on the default branch (`main`).
The weekly run checks out `development`, as the database update does, so
that it tests what is about to be released. The workflow is separate from
`ci.yml`, and none of its jobs is a required check. It has no secrets.
Cachix is a public cache and read-only without a token, so nothing built
here is pushed. That also keeps unfree repacks out of Cachix. The trigger is
`pull_request`, not `pull_request_target`.

The weekly run tests the top 300 and one quarter of ranks 301 to 1000. An
app's quarter is a checksum of its ID modulo 4. It does not depend on the
rank, so no app is left out when the ranking changes. The week decides which
quarter runs. The weeks count from 1970, because the week of the year would
give the same quarter twice after a year with 53 weeks. A manual start can
choose the quarter, for example after a missed run. The daily run and a pull
request test the top 300 only.

- **plan** (ubuntu-24.04, 30 min):
  1. Check out, install Nix as in `ci.yml` and add Cachix read-only.
  2. Download the baseline results (7.4), for the timing-based packing and
     the build budget memo.
  3. Run `scripts/app-matrix plan --quarter $QUARTER --shards $SHARDS
     --allow-build $ALLOW_BUILD`.
  4. Upload `plan.json` and output the shard matrix.
- **shard** (ubuntu-24.04, 75 min):
  1. Check out, run the "Enable KVM" step of `ci.yml` and log `df -h /`,
     `nproc`, `free -g` and `uname -r`.
  2. Install Nix with `system-features = kvm nixos-test` and
     `fallback = false`, and add Cachix read-only.
  3. Run `scripts/app-matrix run --shard $K --plan plan.json --out out/
     --gc-below-gib 10`. The budget is 45 min for realising, wrapping and
     the VM together. Past it no new app starts and the rest are ERROR
     `shard-time-budget`, so the artifact is always uploaded. A FAIL that
     has no time left for its retry keeps its first verdict, with a note. If
     free disk drops under 10 GiB, the run collects garbage outside its own
     `--out-link` roots before the next app.
  4. Upload `out/` as `app-matrix-shard-$K` (30 days).
- **report** (ubuntu-24.04, 15 min):
  1. Download the plan, the shard artifacts and the baseline.
  2. Run `scripts/app-matrix report`.
  3. Write `matrix.md` to `$GITHUB_STEP_SUMMARY`, cut to the 1 MiB limit
     with a pointer to the HTML.
  4. Add `::error` annotations for what turns the run red.
  5. Upload `app-matrix-results` (results.json, matrix.md, matrix.html, 90
     days).

A run is red for one reason: an app works without flatnix and not with it.
In detail, the report job fails when:

- an app that worked in the baseline (8.2) or should work by `expected.json`
  (8.3) is FAIL now with cause `flatnix`. Its control run without flatnix
  passed, or flatnix could not build its wrapper or refused its own profile.
- an app violates the sandbox (FAIL `security`) and did not before
- flatnix stopped sandboxing an app (SKIP `not-sandboxed`)
- more than 10 % of the apps could not be tested. Such a run says nothing
  about flatnix, because the VM, the binary cache or nixpkgs is broken.

Every other new failure is in the report and gets a `::notice`, and the run
stays green:

- the package does not build in nixpkgs, or the binary cache does not have it
- the app fails without flatnix too
- no control run shows that the app works without flatnix. The control run
  could not start it (cause `unknown`), or the app failed before one (FAIL
  `mapping`).

These and the apps in ERROR are the ones that count as not tested. Apps that
`expected.json` records as FAIL or SKIP do not count. Neither do skips that
`apps.json` or flatnix decided. Of the new apps (8.3) only those in ERROR
count.

A FAIL that is in the baseline and in `expected.json` does not fail the run
either. The pass rate starts below 100 %.

### 7.2 Sharding

There are 16 shards by default, and the daily run has 8. They are packed greedily, longest app first, by
the baseline's `times.totalS` per app (45 s without history). Each shard is
capped at 14 GiB of unpacked closure, from the narinfo data the plan already
fetched. Apps on the same Flathub runtime family (GNOME, KDE, freedesktop) go
into the same shard where the time balance allows. That way a shard downloads
GTK or Qt once. Skipped apps take no shard time. `--apps` makes a single shard.

### 7.3 Build gate

The plan job runs one `nix eval` of `appMatrix.plan`, which also
instantiates the `.drv` files. Then each tested app's wrapper gets a
`nix build --dry-run` of its `drvPath^out`, 8 in parallel and without
evaluation. The gate reads the text Nix prints on stderr, because `--json`
names only the target and not what it would build. `nix derivation show`
gives the facts of each derivation it would build. These are not counted:

- fixed-output derivations (downloads)
- trivial builds that compile nothing. They have `preferLocalBuild` or
  `allowSubstitutes = false` (wrappers, desktop items), or use a stdenv
  without a C compiler (`stdenvNoCC`: `runCommand`, `writeText`, symlink
  trees, `buildFHSEnv`'s root file system and launchers).
- flatnix's own packages (served by Cachix)

What is left decides:

| `--allow-build` | rule |
|---|---|
| `none` | anything left is SKIP `not-in-binary-cache (would build: <drvs>)` |
| `repack` (default) | SKIP if anything left needs `big-parallel` or is not named after the app's `pname` (a library would be compiled). The rest is allowed. |
| `all` | build everything (for a warm self-hosted runner) |

On recorded dry runs of the locked nixpkgs (`tests/apps/testdata/`):

- spotify, steam and discord run as repacks (`spotify-…`,
  `steam-unwrapped-…`, `discord-unwrapped-…` from the vendors' downloads).
- thunderbird needs only its wrappers.
- bambu-studio is skipped, because `wxwidgets-3.1.7` would be compiled.

The compile of a free app can slip through, when the derivation is named
after the app and is not `big-parallel`. rustdesk is an example. The 10-min
limit of B1 stops it with SKIP `build-budget-exceeded`, and the result
records its `drvPath`. The next run skips the same `drvPath` at once from
the baseline, so the budget is paid once per nixpkgs change.

### 7.4 Baseline and caching

- The baseline is `app-matrix-results` of the last eight successful
  scheduled runs (`gh run list --workflow app-matrix.yml --event schedule
  --status success -L 8`, then `gh run download`, with `actions: read`). For
  each app the latest result counts. That is a week old for the top 300 and
  four weeks for the others. Eight runs have each quarter twice, so that a
  quarter whose last run was red still has a baseline. The weekly run checks
  out `development`, where changes land. A run that found a regression is not
  successful, so the baseline stays the last good run until the regression is
  gone. Pull request and manual runs compare against it too.
- Normal CI builds and pushes the VM image and driver (`vm-app-matrix`). The
  matrix only substitutes them. flatnix-run, the seccomp filters,
  flatnix-mkprofile and the database come from Cachix as well.
- App closures come from cache.nixos.org (measured on the runner: 278 MiB
  in 1.8 s, 691 MiB in 33 s). The Actions cache (10 GB per repository) is
  not used for the store.
- Wrappers always build locally, in seconds each.
- Results are not cached. Every run tests again.

### 7.5 Time and cost

Measured in the first runs (section 12):

| | typical | worst |
|---|---|---|
| per app (realise and wrap on the host, launch, 10 s alive, checks, teardown) | 20–45 s | about 2.5 min (window timeout plus control run), or a repack's compile (up to the 10 min budget) |
| shard of 11–18 apps: setup 0.5 min, evaluation 1 min, boot 0.5 min, apps with realising and retries 4–19 min | 6–21 min | the 45 min budget |
| run: 16 shards, plan (1 min) and report (0.5 min) | about 150 runner-minutes, 25 min wall clock | |

With a quarter of ranks 301 to 1000 the weekly run tests 330 to 350 apps. At
about 1.25 runner-minutes per app, setup included, that is 410 to 440
runner-minutes. Each of the 16 shards takes about 28 min of its 75 min. With 8
of them at once the run takes about an hour and leaves 12 of the 20 concurrent
jobs to `ci.yml` and the daily run.

Weekly that is about 1,700 runner-minutes a month, free on standard runners
for a public repository. The daily run (7.6) adds about 30 runs a month.
There each shard also builds flatnix's own packages for the new nixpkgs,
which Cachix does not have. Expect a few thousand runner-minutes a month in
all. A shard uses up to 14 GiB of 85 GiB free disk. The results of a weekly
run are about 60 MB, and the shards' own artifacts are about as large.

### 7.6 The daily run on nixos-unstable

`.github/workflows/app-matrix-unstable.yml` calls `app-matrix.yml`
(`workflow_call`) every day at 00:43 UTC. It tests the top 300 only (7.1) and
differs from the weekly run in three more inputs:

- `nixpkgs: nixos-unstable`. The plan job resolves the branch's head with
  `git ls-remote` and runs `nix flake lock --override-input nixpkgs
  github:NixOS/nixpkgs/<rev>` in its checkout. Each shard locks the revision
  that `plan.json` recorded, so all jobs test the derivations the plan
  chose. The locked nixpkgs of the repository is not changed. The header of
  the report names the revision. nixos-unstable advances only after Hydra
  built it, so the apps come from cache.nixos.org as with the lock. Cachix
  has flatnix's own packages for the lock only, so each shard builds them
  within its budget.
- `expected: true`. The report compares the run with `expected.json` (8.3).
  An app that flatnix breaks fails the run (7.1). A better verdict is listed
  and noted.
- `history: app-matrix-unstable.yml`. The baseline (7.4) comes from the last
  successful daily runs. The weekly run's baseline stays the locked nixpkgs,
  and the two never compare with each other. A manual run with
  `nixpkgs: nixos-unstable` takes the daily runs as its baseline too.

The weekly run keeps the locked nixpkgs and compares with `expected.json` as
well. On the lock, an app worse than its expected verdict is a change in
flatnix or in the lock file. The weekly run fails if flatnix breaks the app
(7.1), like for a regression against its baseline (7.4), and lists the apps
that do better than recorded. A manual run compares only when asked (Run workflow:
`nixpkgs`, `expected`).

The daily workflow has its own concurrency group with `cancel-in-progress`,
so a newer daily run replaces one still running. The called workflow's group
includes the nixpkgs branch and the calling workflow's history input. The
daily run, the weekly run and a manual run on nixos-unstable therefore never
cancel each other. At most 4 of the 8 shards run at once (`max-parallel`),
to leave concurrent jobs to `ci.yml`. The weekly run keeps 8 of its 16.

A red daily run means that flatnix breaks an app that should work, or that
too many apps could not be tested (7.1). If flatnix is unchanged since the
last green daily run, a change in nixpkgs brought it out. The report names both runs' revisions. Look at the app's result.
Then fix flatnix, record a `known-issue` with a link, or record
`not-flatnix` when the package itself broke. The entry changes in a pull
request. `expected-diff.json` in the `app-matrix-results` artifact and the
job summary hold the comparison.

## 8. Report

### 8.1 Content

`matrix.md` (the job summary) and `matrix.html` (self-contained,
thumbnails inlined as base64 JPEG of about 10 KB each), in this order:

1. Header: flatnix and nixpkgs revisions, the Flathub snapshot (`source`,
   `fetchedAt`), the number of apps and the quarter, the database date, `allow-build`, the shard count, and
   the counts per status.
2. Regressions (8.2), then security FAILs, then improvements.
3. The main table, by Flathub rank: rank, app (name and ID), attribute
   (`guess` marked), status, category and reason, cause, launch to window
   (s), shell (Wayland or X11), warnings (kinds with counts) and thumbnail
   (HTML only, a link to the full screenshot in the artifact).
4. D-Bus calls Flatpak's proxy refuses too. These are the denials with
   `flatpak` `refuses`, per destination and member, with the apps and the
   number of messages. They are information, not a warning.
5. SKIPs grouped by reason, with the `why`.
6. Apps in the live Flathub top 1000 that are not in `popular.json`. The
   report job fetches the list once, for information only.

### 8.2 Comparison with the baseline

The comparison is per app ID:

- Regression. These are:
  - `pass` or `warn` to `fail` with cause `flatnix`
  - any new `security` FAIL
  - a skip `not-in-binary-cache` to `fail` with cause `flatnix`, an app that
    came back broken
  - an app the baseline tested that is now SKIP `not-sandboxed`, because
    flatnix stopped sandboxing it
- Not a regression:
  - An ERROR or a pass on retry (WARN `flaky`).
  - A FAIL with another cause (7.1). It is listed with that cause under "New
    failures that do not count against flatnix". Otherwise one app that breaks
    on its own would turn the weekly run red and freeze its baseline.
  - A FAIL of an app that `expected.json` marks `flaky` (5.5), unless it is
    a new `security` FAIL or SKIP `not-sandboxed`. The marker counts without
    `--expected` too. It is listed under "New failures of apps known to be
    flaky".
- New warning kinds: a new signature or a new denied destination that
  Flatpak's proxy would not refuse (6, D3), counts ignored.
- Slower: `launchToWindowMs` more than twice and more than 5 s over the
  baseline. This is information, not a regression.
- Improvements, new apps and removed apps. An app that has no entry in
  `expected.json` and was only skipped or in ERROR so far is new as well.

Each regression names both runs' flatnix and nixpkgs revisions. If flatnix
is unchanged, the regression points at nixpkgs.

### 8.3 Comparison with the expected verdicts

With `--expected`, each app of the run is compared with its entry in
`expected.json` (5.5). The result goes to `expected-diff.json` and into a
section after the header of `matrix.md` and the job summary. `matrix.html`
does not show it.

- Worse. Any of these fails the report (unless `--fail-on never`) and gets
  an `::error` annotation:
  - PASS or WARN expected, FAIL now
  - tested before and SKIP `not-sandboxed` now, because flatnix stopped
    sandboxing it
  - a `security` FAIL that the entry does not expect, whatever the entry's
    verdict (PASS, WARN, a FAIL of another step, or a SKIP)

  A FAIL other than `security` whose cause is not `flatnix` is listed as worse
  with the reason and does not fail the run, as in 8.2. A sandbox violation
  always fails it.
- Known flaky: what would be worse, for an entry marked `flaky` (5.5),
  other than a `security` FAIL or SKIP `not-sandboxed`. It is listed with
  the entry's evidence and does not fail the run.
- Better: FAIL expected and PASS or WARN now, or an app skipped before that
  works now. It is listed and noted (`::notice`), so the entry can be
  updated.
- Changed: the same verdict with another failing step or skip reason, for
  information.
- Not compared: ERROR, which is the infrastructure, and the planner's skips
  that say nothing about the app under flatnix (`not-in-binary-cache`,
  `build-budget-exceeded`, `attr-error`, `broken`, `unfree-policy`). Another
  nixpkgs can cause those.
- New: no entry in the file. The app is listed with its result, those that
  flatnix breaks first and with a `::notice`. A new app never fails the
  report. If it worked in an earlier scheduled run, the comparison with the
  baseline (8.2) still does. An app that `apps.json` skips is not listed here.
- For information: new warning kinds of a WARN, and apps not in the run (a
  run of a few apps, or another quarter).

WARN is a working app with notes, so PASS to WARN is not worse by default.
The new kinds are listed. `--strict-warn` counts it as worse, and WARN to
PASS as better. A WARN whose only warning is `flaky` passed on its retry and
counts as PASS either way.

## 9. Local use

- `just app-test <name>...` runs `scripts/app-matrix run --apps <names>
  --out app-matrix-out/<timestamp> --vm-lock "${FLATNIX_VM_LOCK:-}"
  --min-free-gib 4 --max-jobs 2`, then `report` on the result. Names are
  attributes or Flathub IDs. The plan and the gate run for just those
  apps. Keep local runs to a few apps. The full matrix runs in CI.
- `just app-matrix [N]` runs all apps in N shards (default 8), one after
  another. That takes hours on a laptop.
- `scripts/app-matrix --strictness narrowed run --apps <names> ...` runs
  the same apps with the narrowing rules of `strictness = "narrowed"`
  (security-tradeoffs.md 4.14). Give the report the result of a run without
  them as `--baseline`. Its regressions are then the apps the rules break.
  CI does not run this mode. The expected verdicts are for `flathub`.
- `just app-matrix-update` refreshes `popular.json` and proposes rows.
- `just test vm-app-matrix` runs the self-test, `just unit-apps` the unit
  tests.
- Everything graphical runs in the QEMU guest, with its own kernel, headless
  sway, user, home, runtime directory and session bus. The host runs only
  `nix` and the driver, and QEMU has no display. The host's Wayland or X11
  socket, session bus, `/run/user`, `~/.var/app` and Flatpak installation
  are never used. Without `/dev/kvm` the command stops with an error.
- `--keep` leaves the VM running after the last app for debugging. It uses
  the driver's `--interactive`, still without a display. Screenshots and
  logs are in the output folder.

## 10. Fidelity

These parts are the same as on a NixOS user's machine:

- the module, its configuration and its wrap function
- flatnix-run, bwrap, the seccomp filters, Landlock and xdg-dbus-proxy
- the portals and the document portal, dbus-broker and systemd user scopes
- the NixOS kernel and the locked nixpkgs
- Wayland with `wp_security_context_v1`, and Xwayland

These differ:

- There is no GPU, only llvmpipe and lavapipe. First frames are slower. Apps
  that need hardware GL, Vulkan features or VA-API may fail here and work on
  real hardware.
- The session is sway, not GNOME or Plasma. It has no StatusNotifier host
  and only the GTK portal backend. Apps that start to the tray need a skip
  or a hint.
- The camera is a test pattern, and the keyring is unlocked with a fixed
  test password. An app can find a camera and store a secret, but the matrix
  tests neither.
- There is no Steam installation, no account and no game library. Apps built
  around another program's data stop at their own error message.
- There is no network, so login, update and store screens show errors. The
  test only checks that the app starts and stays up.
- The app is not in the system profile. What the system builds from its
  package list does not include it: the app index, the report and the
  `flatpak` shim's list. The VM tests cover those.
- The home is fresh on every run, so first-run dialogs appear. They count as
  windows.
- The store is read over virtiofs. Compare launch times only with earlier
  runs of the matrix.

## 11. Flakiness

| risk | handling |
|---|---|
| slow first frame (llvmpipe, virtiofs) | 60 or 90 s window timeout, hints with a reason, 3 screenshot tries, the retry in a fresh boot. Launch time is never a pass criterion. |
| state leaking between apps in one VM | per-app teardown with a health check, a reboot when it fails, a reboot every 20 apps, the retry of every FAIL in a fresh boot |
| the guest's disk filling up (browser and Electron caches, core dumps) | an 8 GiB disk, alice's home reset to its state at boot after every app, core dumps not stored, a new disk image on every boot. The app that fills the disk gets ERROR `guest-disk-full` and is retried. |
| a new host path not visible in the guest | the guest never looks up a path before the host realised it |
| re-exec, single-instance hand-over, launchers | the app is found by its unit and flatnix scope, not by a PID |
| splash or update windows | any view counts, with hints that have a reason, and a skip if it never settles |
| out of memory with heavy apps | a 4 GiB guest, the OOM line reported, a `memoryMiB` hint for the retry |
| cache.nixos.org or Cachix errors | ERROR `infra`, retried, never a regression |
| an unfree repack's vendor URL gone | ERROR `infra` if it looks like a network error, else FAIL `build`. A person can then set the skip `unfree-not-fetchable` in `apps.json`. |
| timing-dependent warnings | warnings never fail, and the comparison looks at new kinds only |

### RetroArch

`expected.json` marks RetroArch as `flaky` (5.5). It crashes now and then
before its window opens, with and without flatnix:

- In the kernel logs every crash is at the same instruction, offset
  `0x3a0f8f` of the RetroArch 1.22.2 binary. That is in
  `CheckBox::CheckBox(rarch_setting*, QWidget*)` of its Qt settings window,
  which reads a setting through a pointer that is null or not valid yet. The
  fault addresses differ, which looks like uninitialized state or a race.
- Both control runs of the
  [v0.3.1 release run](https://github.com/WitteShadovv/flatnix/actions/runs/51371749993)
  crashed there without flatnix.
- The failures come in clusters, so a single run says little. In runs of
  RetroArch alone on 2026-12-23, 0.3.0 and 0.3.1 failed about as often. A few
  attempts showed no window and have no crash in their logs. The reason is not
  known.

A FAIL of RetroArch is flatnix's only if its log shows a crash somewhere else,
or if repeated runs fail with flatnix where the control run passes.

### The xdg-dbus-proxy log

`FLATNIX_LOG_DBUS=session,system,a11y` makes flatnix-run pass `--log` to the
proxy for those buses (`launcher/src/run/mod.rs`). The proxy writes the log
with `g_print` to its standard output. That is flatnix-run's, and so the app
unit's `stdout.log`. All buses of an instance go through one proxy process,
and the log does not say which bus a line belongs to. The lines
(`flatpak-proxy.c` of xdg-dbus-proxy 0.1.x):

- `C<serial>: -> <dest> call <interface>.<member> at <path>` and
  `... signal ...` for a message from the app, with `(no dest)` for a
  broadcast.
- Directly after it, `*DENIED*` when the name is visible but the call is not
  allowed, or `*HIDDEN*` when the name is not visible at all. ` (ping)`
  follows when the proxy answers the app with an error.
- `B<serial>: <- ...` for messages from the bus, `C<serial>: -> ... fake
  ...` for calls the proxy makes itself, and `*SKIPPED*`, `*REWRITTEN*`
  and `*FILTERED IN*` for messages it let through or rewrote. None of
  these is a denial.

`tests/apps/testdata/proxy-log-recorded.txt` is a real capture from the
`dbus` fixture.

## 12. Calibration

The first runs on GitHub's `ubuntu-24.04` runners (4 cores, 15 GiB of
memory, 85 GiB of free disk, kernel 7.0 azure) measured:

- One shard with gnome-calculator, firefox, kicad and spotify took 30 s for
  the plan and 3 min for the shard. Evaluation was 1 min of that, realising
  and wrapping under 30 s, and the VM with four apps under 2 min. Each app
  took 16 to 21 s in the guest and 2 to 6 s from launch to window. The image
  and driver came from Cachix.
- Flathub's top 100 in 8 shards took about 10 min from the first job to the
  report. Shards took 4.5 to 8.5 min, an app 26 s on average. The slowest
  first window took 11.6 s, and Chromium and Electron apps 5 to 12 s. A
  shard used at most 14 GiB of disk. Blender (2.0 s to its window) and
  FreeCAD (2.8 s) start well within the 60 s timeout under llvmpipe. The
  longest app was a repack the gate allowed, which compiled for 4.5 min.

- Flathub's top 300 in 16 shards took 22 min. 217 apps were tested in 123 min
  of shard time. The shards took 4 to 19 min for their apps.

So the defaults are 16 shards, the 14 GiB cap and a 60 s window timeout (90 s
with zypak). An app without history counts as 45 s. A shard reaches its 45 min
budget only when apps time out in a row.

Every flatnix bug the matrix finds gets a VM test that reproduces it, a
fixture or a small `tests/vm` case. The test fails before the fix.
