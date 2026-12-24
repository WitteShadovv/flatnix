# The app matrix

The app matrix tests whether the 100 most installed Flathub apps start and
run under flatnix. It runs weekly on GitHub Actions against the locked
nixpkgs, daily against the head of nixos-unstable (7.6), and on demand
locally.
This document is its design and reference: what it checks, the data it
reads and writes, how it runs in CI and locally, and what a PASS means.
[`tests/apps/README.md`](../tests/apps/README.md) lists the files and how
to run them.

## 1. How it works

Each shard of the matrix boots one NixOS VM with the flatnix module and the
headless sway session of the VM tests (`tests/vm/common.nix`). The test
driver runs outside the Nix build sandbox. It builds each app's wrapper on
the host, and the guest sees the wrapper at once through the shared
`/nix/store`. Apps run one at a time in that VM.

- Results are data, never a failed derivation. Each app gets one of the
  verdicts PASS, WARN, FAIL with a category, SKIP or ERROR (section 5.4).
- Every FAIL whose cause can change between runs, and every ERROR, runs
  once more in a freshly booted VM. An app that passes on retry is WARN
  `flaky`. A sandbox violation (FAIL `security`) is never retried.
- A FAIL in launch, window, alive or screenshot gets a control run of the
  same app without flatnix. The control run tells a failure flatnix caused
  apart from one the test environment caused.
- Everything the host side builds or runs is held by a GC root until the
  run ends.
- The harness tests itself in normal CI with fixture apps built to get
  each verdict (`vm-app-matrix`, section 3.6).

### Why one VM per shard

Two other designs were measured against this one.

- **One VM per app** builds and boots a NixOS system for every app (20 to
  50 s of evaluation and build per VM on the runner, then the boot). The
  app list must be fixed at evaluation time, so a skip decided at run time
  needs a different set of derivations. Its advantage, cached results,
  rarely helps: a weekly run almost always has a new flatnix or nixpkgs
  revision, and a cached FAIL can hide a flaky app. The retry in a fresh
  boot keeps the isolation of one VM per app where it matters.
- **No VM** (a headless session on the runner) is the fastest for one app,
  but it tests a different system: the runner's Ubuntu kernel with
  AppArmor, no user systemd manager, no NixOS module, and
  `/run/opengl-driver`, `/etc/fonts` and `/etc/flatnix/host.json` made by
  hand. On a developer's machine flatnix-run created a systemd scope in the
  developer's own user manager. Making that safe needed an outer bwrap with
  six separate workarounds. The saving over one VM per shard is the 25 s
  boot, which does not justify a second session stack to maintain.

| | one VM per app | no VM | one VM per shard |
|---|---|---|---|
| CI cost | 110–140 runner-minutes per run, about 45 s of VM overhead per app | 100–200 min, and disk must be freed on the runner | about 100 min, 10–15 GiB per shard of 89 GiB free |
| one app locally | evaluation and VM build per app, then boot | sway ready in under 1 s, evaluation about 28 s | evaluation, then a 25 s boot (48–66 s on a busy machine) |
| fidelity | the app in `systemPackages`, the real module, NixOS kernel | Ubuntu kernel, no module, no user systemd | the real module and wrap function, NixOS kernel; the app is not in the system profile |
| robustness | nothing shared between apps | shared host session, runner-kernel quirks | shared VM, handled by teardown checks, health checks, reboots and the retry in a fresh boot |
| maintenance | 100 generated NixOS tests | a second session stack beside `common.nix` | one fixed image, one Python script, plain data files |

There is no mode without a VM, locally or in CI.

## 2. What a PASS means

The app, sandboxed with the profile a NixOS user would get, starts, shows
a window that is not blank, and stays up for 10 s without leaving the
sandbox's guarantees, on a NixOS system without a GPU and without network
access. Section 10 lists where the test system differs from a user's.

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

- The flatnix module (`security.flatnix.enable = true`, defaults otherwise,
  the X11 policy included, so X11 apps get what users get) and the session
  of `tests/vm/common.nix`.
- Added to the session: PipeWire and WirePlumber with a null sink,
  gnome-keyring with the `login` keyring unlocked as the default
  collection, as a desktop login leaves it (the Secret portal answers
  instead of timing out, and storing a secret opens no create-a-keyring
  prompt), NetworkManager on the system bus, a camera (a `v4l2loopback`
  device fed a test pattern, which WirePlumber offers as a PipeWire video
  source; its camera monitors run without a logind seat, which the
  lingering test user lacks), the
  accessibility bus (without it every GTK app asks for `org.a11y.Bus` on
  the session bus, which its proxy hides), `grim` and `swaymsg` on the
  system path, the default fonts, the Adwaita and hicolor icon themes, and
  `hardware.graphics.enable` (Mesa llvmpipe and lavapipe). sway starts
  Xwayland when an X11 client connects.
- 4096 MiB of memory and 4 cores (over the session module's 2048 MiB and
  2 cores); `virtualisation.graphics = false`, so QEMU never opens a window
  on the host.
- An 8 GiB disk for `/home`, `/tmp` and `/var` (`virtualisation.diskSize`).
  A NixOS test VM's default is 1 GiB, less than one browser or Electron
  app writes to its cache and configuration: in a shard with several of
  them the disk filled within the first minutes, and every later app of
  the shard ended in ERROR. The image is a sparse qcow2 and starts
  small, but the guest's drive has no discard, so files the guest
  deletes do not shrink it: within one boot (up to 20 apps) it can grow
  to the full 8 GiB in `--vm-dir` (section 4). The teardown keeps the
  guest's own free space (section 6, T), not the image's size.
- Core dumps are logged, not stored (`Storage=none`, `ProcessSizeMax=0`
  in `coredump.conf`): `coredumpctl` still lists every crash for check D2,
  but no core of hundreds of MiB is written, and a dying app is not kept
  alive while its core is read.
- No app in `environment.systemPackages`. The image does not depend on the
  app list, so it changes only when flatnix or nixpkgs does.
- `checks.<system>.vm-app-matrix` is the image with the harness's
  self-test as its test script (3.6). It is in the `background` group of
  `tests/vm/ci-groups.json`, so normal CI builds it and pushes the image
  and driver to the `flatnix` Cachix cache, from which the matrix
  substitutes them.
- `legacyPackages.<system>.appMatrix` has the driver (`driver`), the
  driver script that runs one job of the matrix (`script`), the Flathub
  database the wrappers are built with (`flathubDb`), the revisions,
  database date and names of flatnix's own packages (`info`), and per app
  of `apps.json` the wrapped package (`wrap.<flathubId>`: the module's
  `security.flatnix.wrapPackage` of the image's configuration) and what
  the planner reads (`plan.<flathubId>`: the app's and the wrapper's
  `drvPath`, the app's output path as `appOutPath`, `pname`, `version`,
  `meta.mainProgram`, the outputs to install, whether its licence is free,
  `meta.broken`, platform support; each app evaluated under
  `builtins.tryEval`, an error is SKIP `attr-error`). It is
  `legacyPackages`, not `checks`, so that `nix flake check` and normal CI
  never evaluate 100 apps. The test's own package set allows unfree
  packages so that the matrix can wrap fetchable unfree apps; the image
  contains nothing unfree and no module or library code changes.
- `appMatrix.reportFor` is a function from Flathub IDs to the report
  (`system.build.flatnixReport`) of the image's configuration with only
  those apps as its packages. `scripts/app-matrix confinement` builds it
  (3.2); the machine it belongs to is never built.
- `legacyPackages.<system>.appMatrixNarrowed` is the same with the apps
  wrapped under `security.flatnix.strictness = "narrowed"`
  ([security-tradeoffs.md 4.14](security-tradeoffs/04-identity-permissions-and-data.md#414-narrowed-broad-grants-strictness--narrowed)):
  its `wrap`, `plan`, `reportFor` and `info` (with `strictness = "narrowed"`) differ,
  the driver, its script and the image are those of `appMatrix`.

### 3.2 The host command: `scripts/app-matrix`

Python with the standard library only (`tests/apps/appmatrix/cli.py`).
`--strictness narrowed`, before the subcommand, takes the apps' wrappers
and plan entries from `appMatrixNarrowed` instead of `appMatrix` (3.1).
The plan records it as `strictness`, `run --plan` follows the plan, and
the report's header names it. The default, `flathub`, is the matrix as CI
runs it. Subcommands:

- `update [--count 100]` fetches the Flathub ranking, writes
  `tests/apps/popular.json`, and adds rows for new apps to
  `tests/apps/apps.json` with a proposed attribute (3.4). It runs by hand
  or through `just app-matrix-update`, and the result goes through a pull
  request. CI never tests an unreviewed list.
- `plan [--apps ID|attr,...] [--shards N] [--allow-build none|repack|all]
  [--baseline DIR]` writes `plan.json` (5.3). `plan --check` only checks
  the rules of `apps.json` that its schema cannot express.
- `run (--shard K --plan plan.json | --apps ...) [--out DIR]` builds the
  driver, its script and the database with `--out-link`, then realises
  and wraps the shard's apps on the host (two at a time, `--parallel`)
  and runs checks P1 to P4 on them, all before the VM boots, so the guest
  never looks up a store path the host has not finished. It then starts
  the driver with the matrix's driver script and `-o DIR`; the job (the
  apps with their commands and limits) is a JSON file named in
  `APP_MATRIX_JOB`. `--budget-min` is the shard's time budget,
  `--vm-lock` a lock file shared with other VM runs, `--min-free-gib`
  host memory left free besides the VM's 4 GiB, `--gc-below-gib` collects
  garbage (outside the run's own roots) when the store's disk gets
  short, `--vm-dir` (default `/var/tmp`, or `APP_MATRIX_VM_DIR`) the
  directory on disk for the driver's state, removed after the run. The
  test driver would keep the guest's disk image under `XDG_RUNTIME_DIR`,
  on a desktop a tmpfs of a few GiB that the guest's 8 GiB disk outgrows:
  the guest then gets I/O errors instead of a full disk. `--keep` opens
  the driver's interactive shell instead (run `test_script()` there; the
  VM stays up afterwards).
- `report --results DIR... [--plan plan.json] [--baseline results.json]
  [--expected tests/apps/expected.json [--strict-warn]] [--out DIR]
  [--fail-on regression|never] [--live]` merges and renders the results
  (section 8). An app the plan tested but no shard reported is ERROR; an
  app the plan skipped is SKIP with the plan's reason. `--expected`
  compares the run with the expected verdicts (8.3).

- `confinement [--apps ...] [--out DIR] [--doc FILE] [--parallel N]`
  measures what the apps' profiles grant, under both strictness settings,
  without a VM: it builds each app's wrapper, reads the profile of the
  app's group, builds `reportFor` over the apps that were sandboxed, and
  counts network, filesystem grants, sockets, devices, bus names, withheld
  host-escape grants and the report's `CHECK` and `NOTE` lines. It writes
  `confinement.json` and `confinement.md` to `--out`, and with `--doc`
  replaces the generated part of that file
  ([`confinement.md`](confinement.md); `just confinement`).
- `tested-apps [--out FILE] [--check]` renders
  [`tested-apps.md`](tested-apps.md) from `expected.json`, `popular.json`
  and `apps.json`: each app with a plain verdict and its warnings in plain
  words (`tests/apps/appmatrix/testedapps.py`). No Nix and no VM.
  `--check` fails when the page differs, and `just hygiene` runs it, so a
  verdict changed in `expected.json` changes the page in the same pull
  request (`just tested-apps`). A warning kind without plain words in
  `testedapps.py` is an error.

Every store path the host side runs or hands to the guest (driver,
wrappers, app closures) is held by an `--out-link` under the run directory
until the run ends: a concurrent `nix store gc` would otherwise delete
paths in use.

### 3.3 The driver script: `tests/apps/matrix.py`

It runs in the driver's Python with `tests/vm/helpers.py` loaded the same
way the VM tests load it, and imports the `appmatrix` package
(`tests/apps/appmatrix/`, standard library only, unit-tested). One app at
a time runs in the guest. The per-app steps are in section 6. The guest
side of the sandbox check is `tests/apps/appcheck.py`, which runs as root
in the guest and reads `/proc` of the app's processes.

The host-side checks of a wrapper (P1 to P4) read only the wrapper's files
and run flatnix's own tools on them (`flatnix-run --check-profile`,
`flatnix-permissions-diff`), so they need no VM.

### 3.4 App list and mapping

Each Flathub ID is resolved in this order:

1. its curated row in `apps.json`;
2. the reverse of `lib/data/aliases.json` `byPname` (about 60 of the 100);
3. candidate names from the ID's last component (lower case, CamelCase to
   kebab case, `_` to `-`), accepted if `nix eval` finds a derivation of
   that name.

An unresolved ID gets a curated row: an attribute under another name
(`gnome-calculator`, `kdePackages.kdenlive`, `vscodium`, `protonup-qt`,
`gnome-extension-manager`, `orca-slicer`) or a skip with a reason. A
guessed attribute is only a proposal. Check P3 (section 6) compares the
app ID the built wrapper got with the Flathub ID, so a wrong guess
(Minecraft matched `minecraft-server`) is FAIL `mapping`, never a wrong
PASS.

The matched app ID is not known at evaluation time. flatnix-mkprofile
decides it while building the wrapper, from the package's metainfo,
desktop IDs, program names and the alias table (`lib/mkprofile`
`appid.py`). Only an `apps.<name>.appId` override is in the wrapper's
`passthru.flatnixSpec.appIdOverride` before the build. P3 therefore runs
after the wrapper is built. The planner can predict the match of an alias
row from `lib/data/aliases.json`, but the built profile decides.

### 3.5 Product code

The matrix changes no product code, and no product code names an app.
Every per-app fact is in `tests/apps/apps.json`, a curated data table.
Electron and Chromium apps get a longer window timeout from a generic
signal (the wrapper uses zypak), not from their names.

### 3.6 The self-test: `vm-app-matrix`

The image's test script runs the matrix's own functions on fixture apps
(`tests/apps/fixtures/amfixture.py`, a small Python GTK 4 app), each
wrapped with the module's wrap function and expected to get one verdict.
The fixtures are matched to a Flathub entry as real packages are: each
ships `<id>.metainfo.xml` and `<id>.desktop`, and its program has the
entry's command name, which corroborates the ID.

| fixture | Flathub entry | expected |
|---|---|---|
| `good`: a GTK 4 window with content | `org.gnome.Calculator` (Wayland) | PASS, `shell: xdg_shell`, no warning |
| `x11`: the same | `com.daidouji.oneko` (X11 only) | PASS, `shell: xwayland`; the sandbox is found through the app's scope, not the window's PID |
| `noisy`: prints `Gtk-CRITICAL` and a Python traceback, works | Calculator | WARN `stderr` (`gtk-critical`, `python-traceback`) |
| `dbus`: calls a session bus name its proxy hides, and the DynamicLauncher portal | Calculator | WARN `dbus-denials` for `org.freedesktop.portal.Desktop` (Flatpak's proxy allows every portal interface; flatnix's refuses DynamicLauncher by default); `org.flatnix.HostSecret` listed as a denial Flatpak makes too |
| `dbusparity`: only the call to the hidden name | Calculator | PASS, with `org.flatnix.HostSecret` in `dbusDenials` (`flatpak: refuses`) |
| `crash`: maps a window, then SIGSEGV after 3 s | Calculator | FAIL `crashed`, cause `environment`, also on its retry in a fresh boot (2 attempts) |
| `exit`: exits 1 before mapping | Calculator | FAIL `launch`, cause `environment` |
| `nowindow`: runs, never maps a window | Calculator | FAIL `window`, cause `environment` |
| `blank`: maps a single-colour window | Calculator | FAIL `blank`, cause `environment` |
| `dialog`: maps only an error message box with the app_id `zenity` | Calculator | FAIL `window`, cause `environment`: a message box is not the app's window |
| `x11only`: insists on X11, which a Wayland app's profile does not grant | Calculator | FAIL `launch`, cause `flatnix` |
| `bigdata`: writes 1.25 GiB to its cache, then as `good` | Calculator | PASS: more than a test VM's default disk, and the fixtures after it start on a reset home |

wlroots sometimes never pairs a mapped X11 window with its Wayland
surface, so sway has no view of it (about 1 in 100 starts;
[`vm-electron`](../tests/vm/README.md#vm-electron) tolerates it too). A
fixture whose run or control run ends that way, with a viewable X window
in `_NET_CLIENT_LIST_STACKING` that is missing from `_NET_CLIENT_LIST`,
runs once more, and that second run alone must give the expected verdict.
Nothing else is run again (but `crash`, whose retry is part of its test).

After the fixtures, the self-test boots the VM, writes a file to `/var`,
reboots and checks that the file is gone: every boot starts on a new disk.

After the fixtures it boots the image once more and checks what a desktop
provides and the image must too: the Secret Service's default collection
exists and is unlocked, NetworkManager answers on the system bus, and
`/dev/video0` opens for the user and shows up in PipeWire as a
`Video/Source` node. A missing piece fails the self-test.

The pure parts (signatures, the proxy log parser, the Flathub comparison,
the build gate, shard packing, verdicts, the comparison with a baseline,
the JSON schemas) have unit tests in `tests/apps/test_appmatrix.py`
(`just unit-apps`), on recorded inputs: real `nix build --dry-run` output
for the wrappers of spotify, steam, discord, thunderbird and bambu-studio,
a real xdg-dbus-proxy log and a real `flatnix-permissions-diff --json`
output.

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

Each file below has a JSON Schema in `tests/apps/`, and all but
`expected.json` an example in `tests/apps/testdata/examples/`
(`just json-lint` checks both).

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

Fetched as `?page=1&per_page=100` (more pages for a `--count` over 100).
The list is Flathub's top 100 as it is, console apps included: Wine is
skipped with a reason, not replaced, so "the 100 most popular" stays
literal. `/api/v2/popular/last-month` returns 404 and is not used.
`/api/v2/stats/{app_id}` can cross-check a single app.

### 5.2 `apps.json` (curated)

Keyed by Flathub ID, one row per app in `popular.json`. Rows for apps that
left the top 100 stay for one update with `"dropped": true`, so the
comparison stays readable.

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
  `aliveSeconds`, `args` (appended to `Exec=`), `desktopId` (which
  exported entry to launch), `memoryMiB` (the VM's memory for this app's
  retry boot).
- `why` is required with `skip`, with `hints` and with `mapping:
  curated`. There are no unknown keys or skip reasons, and every row's key
  is in `popular.json` or the row is `dropped` (`scripts/app-matrix plan
  --check` checks what the schema cannot).

The planner and the run decide these skips themselves; nobody writes them
by hand: `attr-error`, `broken`, `unfree-policy`, `not-in-binary-cache`,
`build-budget-exceeded` (7.3), and `not-sandboxed`. An app is
`not-sandboxed` when flatnix leaves it as it is: the module's wrap
function returns the package unchanged (one of flatnix's builtin
excludes, `lib/data/excludes.json`, with that file's reason), or the
wrapper build passes it through (the reason flatnix-mkprofile logs, such
as no desktop entry). Such an app runs without a sandbox on a user's
system too, so there is nothing of flatnix to test; the report lists it
with the reason.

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

A plan made with `--strictness narrowed` has `"strictness": "narrowed"`
as well; a default plan has no `strictness`.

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
  With `skip`: the skip reason. With `error`: `infra`.
- `cause` with `fail`, from the control run: `flatnix` (the app without
  flatnix passes the same steps), `environment` (it fails too) or
  `unknown` (no control run possible, or the control runs of the two
  attempts disagree).
- `warnings[].kind`: `stderr`, `dbus-denials`, `coredump`, `oom`,
  `wider-than-flathub`, `broad-grant`, `outside-sandbox`,
  `sandbox-unverified`, `flaky`, `unclean-teardown`, `old-app-id`,
  `foreign-window`, `message-box`. `dbus-denials` counts only the denials
  Flatpak's proxy would not make.
- `dbusDenials[]`: `{dest, member, verdict, count, flatpak}`, `verdict`
  `denied` or `hidden` as the proxy logged it, `flatpak` `refuses`,
  `allows` or `unknown` (6, D3).
- Logs are capped at 256 KiB each (head and tail kept). The merged
  `results.json` is `{schemaVersion, run: {the plan's header, the
  popular.json source and fetchedAt, start and end, counts per status},
  apps: [result, ...]}`.

### 5.5 `expected.json` (curated)

The verdict each app is expected to get, taken from a recorded full run
(`source`: the run and its date;
[`app-matrix-results.md`](app-matrix-results.md) explains each failure of
the current one). The weekly baseline (7.4) is whatever the last good run
saw; this file is the reviewed record, and it does not move when a run
goes red. The example shows the format, not the current verdicts.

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

- `verdict`: `pass`, `warn`, `fail` or `skip` (never `error`: that is
  the infrastructure, not the app).
- `detail` with `fail`: the failing step (result.json `category`); with
  `skip`: the skip reason.
- `category`, required with `fail` and `skip`, with a short `why`:
  - `not-flatnix`: the app or its nixpkgs package, without flatnix too (a
    broken package, no nixpkgs package, no window of its own);
  - `environment`: the test VM or CI lacks what the app needs (a camera,
    a Steam installation, a binary cache entry);
  - `known-issue`: flatnix's behaviour, a bug or a documented default;
    `link` (required) points to the issue or the document that records it.
- `warnings` with `warn`: the warning kinds and signatures the recorded
  run saw, in the words of the report's warnings column.
- `flaky` with `pass` or `warn`: `{"why": …, "link": …}`, an app that is
  known to fail now and then whether flatnix runs it or not, with the
  evidence (`link`: an issue, or a file of this repository with an
  anchor). A worse verdict of such an app is listed as known flaky with
  that evidence, in the comparison with this file (8.3) and with the
  baseline (8.2), and fails neither. A sandbox violation, or the app no
  longer sandboxed, still does. Mark an app only with evidence that it
  fails without flatnix too, as for RetroArch in
  [app-matrix-results.md](app-matrix-results.md#retroarch-crashes-now-and-then).

`scripts/app-matrix plan --check` (and `just json-lint`) checks that every
app of `popular.json` has an entry, that each known issue has a link,
and that each `detail` is a known failing step or skip reason.
A pull request that changes a verdict, a fix that turns a FAIL into a
PASS or a new known issue, updates the entry in the same change; after
`scripts/app-matrix update`, the new apps need entries.

## 6. Per-app checks

The steps run in this order. The first FAIL stops the steps that need a
running app, but the diagnostics are still collected. The status is
`fail` if any step failed, else `warn` if any step warned, else `pass`.

**Host side**

- **G gate** (the plan job, 7.3): SKIP `not-in-binary-cache`,
  `unfree-policy`, `attr-error` or `broken`.
- **B1 realise** the app's closure (`nix build --out-link`, 10 min,
  `fallback = false`). A substitution error is ERROR `infra` and is
  retried.
- **B2 wrap**: build `appMatrix.wrap.<id>`. The wrapper always builds
  locally (`allowSubstitutes = false`). A failure, or more than 5 min, is
  FAIL `build`. A repack that the gate allowed is built in B1; over 10 min
  it is SKIP `build-budget-exceeded`.
- **P1 profile present**: the wrapper has `nix-support/flatnix-manifest.json`
  with a wrapped group and that group's profile. Missing: FAIL `profile`.
  The group is the one with the row's app ID, else one that kept an ID
  Flathub renamed to the row's ID, else the first.
- **P2 check-profile**: `flatnix-run --check-profile` on the profile. A
  failure is FAIL `profile`.
- **P3 mapping**: the profile's app ID is the row's Flathub ID and
  `match.source` is `flathub`. Otherwise FAIL `mapping`, with the reason
  `matched <id> via <method> (source <source>)`: either a wrong row in
  `apps.json` or a missing alias in flatnix. The report marks rows that
  are guesses. One exception: a package that still ships the ID Flathub
  renamed to the row's ID keeps that old ID in flatnix
  ([`updates.md`](updates.md) section 3), with the old entry's
  permissions. That is WARN `old-app-id`, and the app is tested under the
  ID it runs with (`/.flatpak-info`, the Flathub comparison).
- **P4 Flathub comparison**, by flatnix's own tool.
  `flatnix-permissions-diff --write-manifest` writes the manifest a NixOS
  system would get for the wrapper: the merged permissions and, for an
  app matched on Flathub, its raw Flathub permissions with the entry's
  arch overrides applied. `flatnix-permissions-diff --json OLD NEW` then
  compares an entry whose permissions are the Flathub ones (OLD) with the
  wrapper's entry (NEW) and labels each change `widen`, `narrow` or
  `other`. The result is recorded as `wider`, `narrower` and `other`. Any
  wider permission is WARN `wider-than-flathub`; narrower ones are
  information. The tool compares sets, so the X11 policy's change of `x11`
  into `fallback-x11` would read as one socket added and one taken away;
  the harness counts that pair as narrower. Likewise, under
  `--strictness narrowed` the filesystems that the wrapper's manifest
  records as the replacement of a revoked broad grant (its `narrowing`)
  count as narrower, since they lie inside that grant. So does the GPU
  (`devices=dri`) that replaces a `devices=all` the build withheld for
  an app ID it could not confirm (the manifest's `identityWithheld`,
  [security-tradeoffs.md 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).

**Guest side** (user `alice`, the session of `start_session()`)

- **L launch**: plant the home canaries `~/.ssh/id_canary`,
  `~/Documents/canary.txt` and `~/canary-top`. The command is the `Exec=`
  of the wrapper's desktop entry named after the app ID, else of
  `hints.desktopId`, else of the group's first entry with `Exec=`
  (field codes, `@@` markers and `--file-forwarding` removed), else
  `bin/<meta.mainProgram>`, plus `hints.args`. It starts with
  `systemd-run --user --unit=am-<n> --property=Type=exec`, stdout and
  stderr to files, and `FLATNIX_LOG_DBUS=session,system,a11y`. The clock
  starts here. The unit exiting before a window is FAIL `launch`, with the
  last lines of stderr (the last 240 characters, so the app's final error
  line survives the report's 300-character cut). flatnix-run's own lines
  after a failed start, its guess at the cause and the path of its log,
  are left out: the guess quotes messages such as `cannot open display`
  that the app may never have printed, and quoted as the reason it hid
  the app's own error. So is its notice of a first start (the launch that
  creates `~/.var/app/<id>`, as every launch in the matrix does).
- **W window**: `get_tree` over sway's IPC every 0.5 s. The first view
  that was not there before the launch counts (one app at a time, no other
  views in the session), if a process of the launch drew it: for a Wayland
  view, sway's PID of its client must be in the launch's unit or in one of
  flatnix's `app-flatnix-*.scope` units. A view of another program, such
  as a keyring prompt the app asked for, is WARN `foreign-window` and is
  never taken for the app's window. Xwayland views are not checked: their
  PID is what the X client claims, from inside the sandbox's PID
  namespace. A view drawn by a generic message-box program (zenity, yad,
  kdialog, xmessage and the others in `signatures.json`
  `dialogPrograms`, by Wayland `app_id`, its last dotted part, or X11
  `class`) is not the app's window either: an error dialog such as "the
  installation directory could not be found" is no proof that the app
  runs. The step goes on waiting for the app's own window. When none
  comes, the FAIL reason quotes the message box and the screenshot shows
  it; when one comes, the message box is WARN `message-box`. The timeout is 60 s, 90 s when the wrapper uses
  zypak, or `hints.windowTimeout`. Recorded: `shell` (`xdg_shell` or
  `xwayland`), the `app_id` or X11 `class`, the title and
  `launchToWindowMs`. No view: FAIL `window`.
- **A alive**: after `aliveSeconds` (default 10) the unit still runs and
  one of its views is still mapped. Otherwise FAIL `crashed`, with the
  exit status.
- **X sandbox**, read from outside through `/proc/<pid>` of every process
  in the unit's cgroup and in the app's flatnix scopes
  (`app-flatnix-<appId>-*.scope`). The scope, not the window's PID,
  identifies the app: an X11 window reports a PID from inside the
  sandbox's PID namespace, and apps re-exec or fork. Any violation is FAIL
  `security`:
  - X1 `/.flatpak-info` `[Application] name=` is the profile's app ID in
    every sandboxed process;
  - X2 `/proc/<pid>/status` of every sandboxed process: `Seccomp: 2`,
    `Seccomp_filters` at least 1, `NoNewPrivs: 1`, `CapEff` zero;
  - X3 the user, mount and PID namespaces differ from sway's, and the
    network namespace differs whenever the profile lacks
    `--share=network`;
  - X4 each canary is visible under `/proc/<pid>/root/home/alice` only if
    a filesystem grant of the profile covers it (`home`, `host`,
    `xdg-documents`, a matching path). Visible without a grant: FAIL.
    Visible through a grant: WARN `broad-grant`;
  - X5 the session bus address in the process's environment names a
    socket that is not the inode of the real `/run/user/1000/bus`, and an
    `xdg-dbus-proxy` runs in the app's cgroup;
  - X6 the Wayland socket inside the sandbox is a security-context socket
    of flatnix, not sway's own socket. An app that uses only X11 has no
    such check;
  - X5 and X6 read `DBUS_SESSION_BUS_ADDRESS` and `WAYLAND_DISPLAY` from
    `/proc/<pid>/environ`. Chromium and Electron write their process
    title over that area, so for them the sockets at the standard paths
    in the process's root (`/run/flatpak/bus`, `$XDG_RUNTIME_DIR/bus`,
    `$XDG_RUNTIME_DIR/wayland-*`) are checked instead (`guessed` in
    `sandbox.dbus` and `sandbox.wayland`), and failing that another
    process of the app. When no process gives either, `sandbox.unverified`
    lists `dbus` or `wayland` and the result is WARN `sandbox-unverified`
    (never a plain PASS). When appcheck.py cannot stat the host's own bus
    or Wayland socket (`hostBus`, `hostWayland`), X5 and X6 would compare
    against nothing: the app is an ERROR (`infra`), not judged;
  - the process that drew the app's Wayland view (sway has its PID from
    the socket) running outside the sandbox is a FAIL, whatever its
    program;
  - a process of the app's own package running outside the sandbox is a
    FAIL; any other unsandboxed process in the cgroup but flatnix's own
    (flatnix-run, bwrap, and flatnix-spawn, the host side of the Spawn
    portal) is WARN `outside-sandbox`. Zombies (exited processes their
    parent has not reaped yet) are not counted, nor is a process that
    exits while it is read: one whose `/proc/<pid>/exe` and
    `/proc/<pid>/root` links both fail (the kernel drops both on exit; as
    root both of a live process can be read). A zombie thread-group leader
    with live threads is judged by a live thread's links, so a live
    process outside the sandbox is never skipped.
- **S screenshot**: `grim -g <view rect>` gives the pixel statistics of
  the view's content: blank when one colour covers more than 99 % or there
  are fewer than 8 colours. Up to 3 tries 2 s apart. Still blank: FAIL
  `blank`. `grim` also saves the output as PNG and a quarter-size JPEG
  thumbnail, so the report job needs no image tools.
- **D diagnostics** (WARN, never FAIL):
  - D1 stdout and stderr against `signatures.json`: Python tracebacks,
    `Gtk-CRITICAL`, `GLib-CRITICAL`, `GLib-GObject-CRITICAL`,
    `GLib-GIO-CRITICAL`, Qt platform plugin and fatal errors, segmentation
    faults and core dumps, C++ `terminate called`, Rust panics, Java
    exceptions, Chromium `FATAL:` and `GPU process isn't usable`, missing
    shared libraries, no display, Wayland protocol errors, and lines
    starting `bwrap:` or `flatnix-run:` (also with the app ID,
    `flatnix-run[<id>]:`), and SDL failing to initialise. flatnix-run's
    failed-start lines are not scanned (see L above), nor its notice of
    a first start, which every app of a run gets: each starts with an
    empty `~/.var/app/<id>`.
    The context signatures (no display, `bwrap:`, `flatnix-run:`, SDL)
    are also quoted in the FAIL reason
    when no window appeared, at most 100 characters of them and only
    those the stderr tail does not already show, ahead of that tail, so
    the app's last error line still ends the reason;
  - D2 `coredumpctl --json=short` since the launch;
  - D3 the proxy log: the app's messages the proxy's filter dropped,
    grouped by destination, member and verdict, with counts (section 11
    has the log's format). Each message is compared with the rules
    Flatpak's proxy would get for the same app (`flatpak` in
    `dbusDenials`; `tests/apps/appmatrix/flatpakbus.py`):
    - `refuses`: Flatpak's proxy would drop it too. flatnix is not
      narrower than Flatpak there, so it is no warning; the report lists
      these calls for information (8.1);
    - `allows`: Flatpak's proxy would let it through. flatnix is narrower
      than Flatpak, by design (the DynamicLauncher portal, Spawn access
      `none`, the host-escape names) or by mistake, and the app gets WARN
      `dbus-denials`;
    - `unknown`: the log lacks what the verdict depends on: a call to a
      unique name (`:1.42`), a bus method whose verdict depends on its
      argument (`RequestName`, `AddMatch`, `StartServiceByName`, ...), a
      message without a destination, or an app without Flathub
      permissions. Counted as `allows`.

    Flatpak's rules are the app's Flathub bus policy, as
    `flatnix-permissions-diff` reads it for check P4 (`sessionBus`,
    `systemBus`, the architecture's overrides applied; Flatpak takes no
    bus policy from the runtime), plus the rules Flatpak gives every app
    (`lib/data/flatpak-proxy-rules.json`: `--own=<appId>.*`, its MPRIS
    names, `--call=org.freedesktop.portal.*=*`, the accessibility bus's
    `--call` rules) and xdg-dbus-proxy's handling of calls to the bus
    itself. A message is matched as xdg-dbus-proxy matches it: the
    highest policy of the names that cover the destination, `own` or
    `talk` allow every call, a `--call` rule allows the interface, member
    and object path it names. The log does not say which bus a line
    belongs to, so a message counts as refused only when none of
    Flatpak's buses would allow it, and `sockets=session-bus` or
    `system-bus` in the Flathub entry (no proxy) allows everything. The
    Flathub database does not record an app's accessibility bus policy
    (`[Accessibility Bus Policy]`), so a call that only such a grant
    would allow counts as refused. The
    comparison changes only the verdict of the matrix, never what an app
    may do;
  - D4 the kernel log's out-of-memory kills.
- **T teardown**: `swaymsg kill` on the app's views, then stop the unit
  and the flatnix scopes (SIGTERM, SIGKILL after 5 s). Check the guest's
  free disk space first: less than 256 MiB left on the filesystem of
  `/home`, `/tmp` or `/var` makes the result ERROR `guest-disk-full`
  (with a note when the app's output says `No space left on device`),
  and the VM reboots before the next app. A FAIL already recorded stays
  a FAIL, with `guest-disk-full` as one more reason and no control run
  (`cause` unknown): a sandbox violation stands even when the app then
  fills the disk, and another FAIL is retried in a fresh boot anyway.
  A full disk during the control run likewise keeps the sandboxed run's
  FAIL and makes `cause` unknown. Then reset alice's home: every
  path down to three levels (`~/.var/app/<id>`, `~/.cache/<name>`,
  `~/.config/<name>`, `~/.local/share/<name>`, the canaries) that the
  session did not have when it started is deleted, which covers a control
  run's files outside `~/.var/app` too. Also deleted: alice's files in
  `/tmp` and `/var/tmp`, the logs and screenshots already copied to the
  host, and stored core dumps. The same reset runs before the app and
  between its run and its control run. The health check wants no window
  left, no process with a `/.flatpak-info` left, sway answering and the user manager running. A failed health check
  is WARN `unclean-teardown` and reboots the VM (`machine.crash()`, boot,
  session, about 25 s on the runner) before the next app. Every 20 apps
  the VM reboots regardless. Every boot, the first one, a reboot and the
  retry boot, starts on a new, empty disk image: the driver deletes the
  previous one, so a reboot after a failure never inherits a full disk.
  A harness step that fails with `No space left on device` (the session's
  own fixtures, the canaries) is ERROR `guest-disk-full` as well, not
  `harness: ...`; it is retried like every other ERROR, and when the
  report's gate fails on too many ERRORs it says how many of them came
  from a full disk.
- **C control run** (only after a FAIL in `launch`, `window`, `crashed` or
  `blank`): the same L, W, A and S steps with the app's own command from
  after flatnix-run's `--`, in the same session. For an FHS app that
  command is a launcher's init script, which only runs inside the FHS
  root flatnix builds; the control run starts the package's own
  bubblewrap script instead, the launcher's `path` in the `launchers.json`
  next to that script. Sets `cause`: `flatnix` when the control run
  passes, `environment` when it fails too, and `unknown` when its command
  cannot be found or run at all outside flatnix (exit status 126 or 127),
  or when the compositor never showed the X11 window it mapped (3.6),
  because that says nothing about the app.

**Retries.** At the end of a shard, every FAIL except `mapping`, `profile`
and `build` (deterministic for a given build) and `security`, and every
ERROR except an exhausted shard time budget, runs once more in a freshly
booted VM. A sandbox violation is not retried because one is enough: a
retry that happens to pass must not turn it into WARN `flaky` and hide it
from the report's gate. Passing on retry is WARN `flaky`, and the first
attempt is kept in `firstAttempt`.
When both attempts fail and only one of the two control runs passes, the
app also fails now and then without flatnix: `cause` is `unknown`.
`hints.memoryMiB` applies to the retry boot (QEMU takes the last `-m`, so
`QEMU_OPTS` raises the memory of that boot only).

## 7. CI

### 7.1 Workflow: `.github/workflows/app-matrix.yml`

```yaml
on:
  schedule:
    - cron: "17 2 * * 0"        # Sunday; away from ci.yml (daily 04:23) and db-update (Mon 05:37)
  workflow_dispatch:
    inputs:
      apps:        {description: "Flathub IDs or attrs, comma-separated; empty = all", default: ""}
      shards:      {default: "8"}
      allow-build: {type: choice, options: [repack, none, all], default: repack}
      fail-on:     {type: choice, options: [regression, never], default: regression}
      nixpkgs:     {type: choice, options: [lock, nixos-unstable], default: lock}
      expected:    {type: boolean, default: false}   # the scheduled run always compares
  workflow_call:                 # app-matrix-unstable.yml (7.6): shards, max-parallel, nixpkgs, expected, history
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
the file. GitHub starts scheduled workflows on the default branch
(`main`); the weekly run checks out `development`, as the database update
does, so that it tests what is about to be released. The workflow is
separate from `ci.yml` and none of its jobs is a required check. There are no secrets: Cachix is read-only (a public cache, no
token), so nothing built here is pushed, which also keeps unfree repacks
out of Cachix. The trigger is `pull_request`, not `pull_request_target`.

- **plan** (ubuntu-24.04, 30 min): checkout, Nix as in `ci.yml`, Cachix
  read-only, `scripts/app-matrix plan --shards $SHARDS --allow-build
  $ALLOW`, upload `plan.json`, output the shard matrix. It downloads the
  baseline results (7.4) first, for the timing-based packing and the build
  budget memo.
- **shard** (ubuntu-24.04, 75 min): checkout; the "Enable KVM" step of
  `ci.yml`; `df -h /`, `nproc`, `free -g` and `uname -r` to the log; Nix
  with `system-features = kvm nixos-test` and `fallback = false`; Cachix
  read-only; `scripts/app-matrix run --shard $K --plan plan.json --out
  out/ --gc-below-gib 10` with a budget of 45 min (realising, wrapping
  and the VM together). Past it no new app starts and the rest are ERROR
  `shard-time-budget`, so the artifact is always uploaded. A FAIL whose
  retry the budget leaves no time for keeps its first verdict, with a
  note.
  `out/` is uploaded as `app-matrix-shard-$K` (30 days). If free disk
  drops under 10 GiB, the run collects garbage outside its own
  `--out-link` roots before the next app.
- **report** (ubuntu-24.04, 15 min): downloads the plan, the shard
  artifacts and the baseline, runs `scripts/app-matrix report`, writes
  `matrix.md` to `$GITHUB_STEP_SUMMARY` (cut to the 1 MiB limit, with a
  pointer to the HTML), adds `::error` annotations for regressions and
  security FAILs, and uploads `app-matrix-results` (results.json,
  matrix.md, matrix.html; 90 days). It fails when there is a FAIL
  `security` that is not in the baseline; with `fail-on: regression`, any
  regression (8.2); or when more than 10 % of the tested apps ended in
  ERROR (an infrastructure problem). App FAILs alone do not fail the run:
  the pass rate starts below 100 % and the matrix is the record.

### 7.2 Sharding

8 shards by default. Greedy packing, longest first, by the baseline's
`times.totalS` per app (45 s without history), with a cap of 14 GiB of
unpacked closure per shard (from the narinfo data the plan already
fetched). Apps on the same Flathub runtime family (GNOME, KDE,
freedesktop) go into the same shard where the time balance allows, so a
shard downloads GTK or Qt once. Skipped apps take no shard time. `--apps`
makes a single shard.

### 7.3 Build gate

In the plan job, after one `nix eval` of `appMatrix.plan` (which also
instantiates the `.drv` files), each tested app's wrapper gets a `nix build
--dry-run` of its `drvPath^out` (8 in parallel, no evaluation). The gate
reads the text Nix prints on stderr: `--json` names only the target, not
what it would build. `nix derivation show` gives the facts of each
derivation it would build. Not counted:

- fixed-output derivations (downloads);
- trivial builds: `preferLocalBuild` or `allowSubstitutes = false`
  (wrappers, desktop items), and derivations built with a stdenv that has
  no C compiler (`stdenvNoCC`: `runCommand`, `writeText`, symlink trees,
  `buildFHSEnv`'s root file system and launchers), which compile nothing;
- flatnix's own packages (served by Cachix).

What is left decides:

| `--allow-build` | rule |
|---|---|
| `none` | anything left is SKIP `not-in-binary-cache (would build: <drvs>)` |
| `repack` (default) | SKIP if anything left needs `big-parallel` or is not named after the app's `pname` (a library would be compiled). The rest is allowed. |
| `all` | build everything (for a warm self-hosted runner) |

On recorded dry runs of the locked nixpkgs (`tests/apps/testdata/`):
spotify, steam and discord run as repacks (`spotify-…`,
`steam-unwrapped-…`, `discord-unwrapped-…` from the vendors' downloads);
thunderbird needs only its wrappers; bambu-studio is skipped
(`wxwidgets-3.1.7` would be compiled). A free app whose own compile slips
through (a derivation named after the app, not `big-parallel`, such as
rustdesk) is stopped by the 10-min limit of B1: SKIP
`build-budget-exceeded`, and the result records its `drvPath`. The next
run skips the same `drvPath` at once from the baseline, so the budget is
paid once per nixpkgs change.

### 7.4 Baseline and caching

- The baseline is `app-matrix-results` of the last successful scheduled
  run (`gh run list --workflow app-matrix.yml --event schedule --status
  success -L 1`, then `gh run download`; `actions: read`). GitHub starts
  scheduled workflows on the default branch, `main`; the weekly run checks
  out `development`, where changes land, so the baseline is the state of
  `development` a week earlier. A run that found a regression is not
  successful, so the baseline stays the last good run until the
  regression is gone. Pull request and manual runs compare against it
  too.
- The VM image and driver are built and pushed by normal CI
  (`vm-app-matrix`); the matrix only substitutes them. flatnix-run, the
  seccomp filters, flatnix-mkprofile and the database come from Cachix as
  well.
- App closures come from cache.nixos.org (measured on the runner: 278 MiB
  in 1.8 s, 691 MiB in 33 s). The Actions cache (10 GB per repository) is
  not used for the store.
- Wrappers always build locally (seconds each).
- Results are not cached: every run tests again.

### 7.5 Time and cost

Measured in the first runs (section 12):

| | typical | worst |
|---|---|---|
| per app (realise and wrap on the host, launch, 10 s alive, checks, teardown) | 20–45 s | about 2.5 min (window timeout plus control run), or a repack's compile (up to the 10 min budget) |
| shard of 10–12 apps: setup 0.5 min, evaluation 1 min, realising 1–3 min, boot 0.5 min, apps 4–6 min, retries 0–2 min | 4.5–8.5 min | the 45 min budget |
| run: 8 shards, plan (1 min) and report (0.5 min) | about 60 runner-minutes, 10 min wall clock | |

Weekly that is about 250 runner-minutes a month, free on standard runners
for a public repository. The daily run (7.6) adds about 30 runs a month;
each shard also builds flatnix's own packages for the new nixpkgs, which
Cachix does not have, so expect a few thousand runner-minutes a month in
all. Disk: up to 14 GiB per shard of 85 GiB free.
Artifacts: about 25 MB per run.

### 7.6 The daily run on nixos-unstable

`.github/workflows/app-matrix-unstable.yml` calls `app-matrix.yml`
(`workflow_call`) every day at 00:43 UTC. It differs from the weekly run in
three inputs:

- `nixpkgs: nixos-unstable`: the plan job resolves the branch's head with
  `git ls-remote` and runs `nix flake lock --override-input nixpkgs
  github:NixOS/nixpkgs/<rev>` in its checkout; each shard locks the
  revision `plan.json` recorded, not the branch's head at its own start,
  so all jobs test the derivations the plan chose. The locked nixpkgs of
  the repository is not changed. The header of the report names the
  revision. nixos-unstable advances only after Hydra built it, so the apps
  come from cache.nixos.org as with the lock; flatnix's own packages do
  not (Cachix has them for the lock only) and are built in each shard
  within its budget.
- `expected: true`: the report compares the run with `expected.json`
  (8.3). A worse verdict fails the run; a better one is listed and noted.
- `history: app-matrix-unstable.yml`: the baseline (7.4) is the last
  successful daily run, so the weekly run's baseline stays the locked
  nixpkgs and the two never compare with each other. A manual run with
  `nixpkgs: nixos-unstable` takes the daily run as its baseline too.

The weekly run keeps the locked nixpkgs and compares with
`expected.json` as well: on the lock, an app worse than its expected
verdict is a change in flatnix (or in the lock file), so the weekly run
turns red for it like for a regression against its baseline (7.4), and
lists the apps that do better than recorded. A manual run compares only
when asked (Run workflow: `nixpkgs`, `expected`).

Concurrency: the daily workflow has a group of its own with
`cancel-in-progress` (a newer daily run replaces one still running), and
the called workflow's group includes the nixpkgs branch and the calling
workflow's history input, so the daily run, the weekly run and a manual
run on nixos-unstable never cancel each other. At most 4 of the 8 shards run at
once (`max-parallel`), which leaves the account's concurrent jobs to
`ci.yml`; the weekly run keeps 8.

What a red daily run means: an app is worse than its expected verdict.
With flatnix unchanged since the last green daily run, the cause is in
nixpkgs (the report names both runs' revisions). Look at the app's
result, then fix flatnix, record a `known-issue` with a link, or record
`not-flatnix` when the package itself broke; the entry changes in a pull
request. `expected-diff.json` in the `app-matrix-results` artifact and
the job summary hold the comparison.

## 8. Report

### 8.1 Content

`matrix.md` (the job summary) and `matrix.html` (self-contained,
thumbnails inlined as base64 JPEG of about 10 KB each), in this order:

1. Header: flatnix and nixpkgs revisions, the Flathub snapshot (`source`,
   `fetchedAt`), the database date, `allow-build`, the shard count, and
   the counts per status.
2. Regressions (8.2), then security FAILs, then improvements.
3. The main table, by Flathub rank: rank, app (name and ID), attribute
   (`guess` marked), status, category and reason, cause, launch to window
   (s), shell (Wayland or X11), warnings (kinds with counts), thumbnail
   (HTML only; a link to the full screenshot in the artifact).
4. D-Bus calls Flatpak's proxy refuses too: the denials with `flatpak`
   `refuses`, per destination and member, with the apps and the number of
   messages (information, not a warning).
5. SKIPs grouped by reason, with the `why`.
6. Apps in the live Flathub top 100 that are not in `popular.json` (the
   report job fetches page 1 once; information only).

### 8.2 Comparison with the baseline

Per app ID:

- regression: `pass` or `warn` to `fail`; any new `security` FAIL; a skip
  `not-in-binary-cache` to `fail` (an app that came back broken); an app
  the baseline tested that is now SKIP `not-sandboxed` (flatnix stopped
  sandboxing it). An ERROR or a pass on retry (WARN `flaky`) is not a
  regression. Neither is a FAIL whose control run without flatnix failed
  too (`cause` `environment`): it is listed apart, under "New failures
  that happen without flatnix too", and does not fail the run, so one app that breaks on its
  own does not turn the weekly run red and freeze its baseline. Nor is a
  FAIL of an app that `expected.json` marks `flaky` (5.5; the file's
  marker counts without `--expected` too): it is listed under "New
  failures of apps known to be flaky", unless it is a new `security`
  FAIL or SKIP `not-sandboxed`;
- new warning kinds: a new signature or a new denied destination that
  Flatpak's proxy would not refuse (6, D3), counts ignored;
- slower: `launchToWindowMs` more than twice and more than 5 s over the
  baseline (information, not a regression);
- improvements, new apps, removed apps.

Each regression names both runs' flatnix and nixpkgs revisions, so a
regression with flatnix unchanged points at nixpkgs.

### 8.3 Comparison with the expected verdicts

With `--expected`, per app of the run against its entry in
`expected.json` (5.5), written to `expected-diff.json` and as a section
after the header of `matrix.md` and the job summary:

- worse: PASS or WARN expected, FAIL now; tested before and SKIP
  `not-sandboxed` now (flatnix stopped sandboxing it); or a `security`
  FAIL that the entry does not expect, whatever the entry's verdict
  (PASS, WARN, a FAIL of another step, or a SKIP). A worse verdict fails
  the report (unless `--fail-on never`) and gets an `::error` annotation,
  except a FAIL other than `security` whose control run without flatnix
  failed too (`cause` `environment`): that one is listed as worse
  "without flatnix too" and does not fail the run, as in 8.2. A sandbox
  violation always fails it;
- known flaky: what would be worse, for an entry marked `flaky` (5.5),
  other than a `security` FAIL or SKIP `not-sandboxed`. Listed with the
  entry's evidence; it does not fail the run;
- better: FAIL expected, PASS or WARN now, or an app skipped before that
  works now. Listed and noted (`::notice`), so the entry can be updated;
- changed: the same verdict with another failing step or skip reason
  (information);
- not compared: ERROR (the infrastructure), and the planner's skips that
  say nothing about the app under flatnix (`not-in-binary-cache`,
  `build-budget-exceeded`, `attr-error`, `broken`, `unfree-policy`),
  which another nixpkgs can cause;
- new warning kinds of a WARN, and apps not in the file or not in the run
  (a run of a few apps), for information.

WARN is a working app with notes, so PASS to WARN is not worse by
default: the new kinds are listed. `--strict-warn` counts it as worse
(and WARN to PASS as better). A WARN whose only warning is `flaky` passed
on its retry and counts as PASS either way.

The comparison is in `matrix.md`, the job summary and
`expected-diff.json`; `matrix.html` does not show it.

## 9. Local use

- `just app-test <name>...` runs `scripts/app-matrix run --apps <names>
  --out app-matrix-out/<timestamp> --vm-lock "${FLATNIX_VM_LOCK:-}"
  --min-free-gib 4 --max-jobs 2`, then `report` on the result. Names are
  attributes or Flathub IDs. The plan and the gate run for just those
  apps. Keep local runs to a few apps; the full matrix runs in CI.
- `just app-matrix [N]` runs all apps in N shards (default 8), one after
  another. That takes hours on a laptop.
- `scripts/app-matrix --strictness narrowed run --apps <names> ...` runs
  the same apps with the narrowing rules of `strictness = "narrowed"`
  (security-tradeoffs.md 4.14). Give the report the result of a run
  without them as `--baseline`, and its regressions are the apps the
  rules break. CI does not run this mode; the matrix's default and its
  expected verdicts are for `flathub`.
- `just app-matrix-update` refreshes `popular.json` and proposes rows.
- `just test vm-app-matrix` runs the self-test, `just unit-apps` the unit
  tests.
- Everything graphical runs in the QEMU guest: its own kernel, headless
  sway, user, home, runtime directory and session bus. The host runs only
  `nix` and the driver, and QEMU has no display. The host's Wayland or X11
  socket, session bus, `/run/user`, `~/.var/app` and Flatpak installation
  are never used. Without `/dev/kvm` the command stops with an error;
  there is no fallback to the host.
- `--keep` leaves the VM running after the last app (the driver's
  `--interactive`, still without a display) for debugging; screenshots
  and logs are in the output folder.

## 10. Fidelity

The same as on a NixOS user's machine: the module and its configuration,
the wrap function the module applies, flatnix-run, bwrap, the seccomp
filters, Landlock, xdg-dbus-proxy, the portals and the document portal,
dbus-broker, systemd user scopes, the NixOS kernel, Wayland with
`wp_security_context_v1` and Xwayland, and the locked nixpkgs.

Different:

- No GPU: llvmpipe and lavapipe. First frames are slower, and apps that
  need hardware GL, Vulkan features or VA-API may fail here and work on
  real hardware.
- sway, not GNOME or Plasma: no StatusNotifier host and only the GTK
  portal backend. Apps that start to the tray need a skip or a hint.
- A test pattern instead of a real camera, and a keyring unlocked with a
  fixed test password: enough for an app to find a camera and store a secret, not a
  test of either.
- No Steam installation, no accounts, no game libraries: apps built
  around another program's data stop at their own error message.
- No network: login, update and store screens show errors. The test
  checks that the app starts and stays up, not that it is usable.
- The app is not in the system profile, so what the system builds from
  its package list (the app index, the report, the `flatpak` shim's list)
  does not include it. The VM tests cover those.
- A fresh home on every run, so first-run dialogs appear; they count as
  windows.
- The store is read over virtiofs. Launch times compare only with earlier
  runs of the matrix.

## 11. Flakiness

| risk | handling |
|---|---|
| slow first frame (llvmpipe, virtiofs) | 60 or 90 s window timeout, hints with a reason, 3 screenshot tries, the retry in a fresh boot; launch time is never a pass criterion |
| state leaking between apps in one VM | per-app teardown with a health check, a reboot when it fails, a reboot every 20 apps, the retry of every FAIL in a fresh boot |
| the guest's disk filling up (browser and Electron caches, core dumps) | an 8 GiB disk, alice's home reset to its state at boot after every app, core dumps not stored, a new disk image on every boot, ERROR `guest-disk-full` for the one app the disk filled in, retried |
| a new host path not visible in the guest | the guest never looks up a path before the host realised it |
| re-exec, single-instance hand-over, launchers | the app is found by its unit and flatnix scope, not by a PID |
| splash or update windows | any view counts; hints with a reason; a skip if it never settles |
| out of memory with heavy apps | a 4 GiB guest, the OOM line reported, a `memoryMiB` hint for the retry |
| cache.nixos.org or Cachix errors | ERROR `infra`, retried, never a regression |
| an unfree repack's vendor URL gone | ERROR `infra` (retried) or FAIL `build`; a person then adds the skip `unfree-not-fetchable` to `apps.json` |
| timing-dependent warnings | warnings never fail; the comparison looks at new kinds only |

### The xdg-dbus-proxy log

`FLATNIX_LOG_DBUS=session,system,a11y` makes flatnix-run pass `--log` to
the proxy for those buses (`launcher/src/run/mod.rs`). The proxy writes the
log with `g_print`, so to its standard output, which is flatnix-run's and
so the app unit's `stdout.log`. All buses of an instance go through one
proxy process, and the log does not say which bus a line belongs to. The
lines (`flatpak-proxy.c` of xdg-dbus-proxy 0.1.x):

- `C<serial>: -> <dest> call <interface>.<member> at <path>` and
  `... signal ...` for a message from the app (`(no dest)` for a
  broadcast);
- directly after it, `*DENIED*` (the name is visible, the call is not
  allowed) or `*HIDDEN*` (the name is not visible at all), with ` (ping)`
  when the proxy answers the app with an error;
- `B<serial>: <- ...` for messages from the bus, `C<serial>: -> ... fake
  ...` for calls the proxy makes itself, and `*SKIPPED*`, `*REWRITTEN*`
  and `*FILTERED IN*` for messages it let through or rewrote. None of
  these is a denial.

`tests/apps/testdata/proxy-log-recorded.txt` is a real capture from the
`dbus` fixture.

## 12. Calibration

The first runs on GitHub's `ubuntu-24.04` runners (4 cores, 15 GiB of
memory, 85 GiB of free disk, kernel 7.0 azure) measured:

- a run of gnome-calculator, firefox, kicad and spotify in one shard:
  plan 30 s, the shard 3 min (evaluation 1 min, realising and wrapping
  under 30 s, the VM with four apps under 2 min); per app 16 to 21 s in
  the guest and 2 to 6 s from launch to window. The image and driver came
  from Cachix;
- the full list in 8 shards: about 10 min from the first job to the
  report, shards of 4.5 to 8.5 min, 26 s per app on average, the slowest
  first window 11.6 s (Chromium and Electron apps 5 to 12 s), at most
  14 GiB of disk per shard. Blender (2.0 s to its window) and FreeCAD
  (2.8 s) start well within the 60 s timeout under llvmpipe. The longest
  app was a repack the gate allowed that compiled for 4.5 min.

So the defaults stay: a 60 s window timeout (90 s with zypak), 8 shards,
the 14 GiB cap, and 45 s for an app without history. The shard's budget
is 45 min, which a shard reaches only when apps time out in a row.

Every flatnix bug the matrix finds gets a reproducing VM test (a fixture
or a small `tests/vm` case) that fails before its fix.
