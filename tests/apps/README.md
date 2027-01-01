# The app matrix

Tests whether Flathub's most installed apps start under flatnix and show
a window that is not blank, each in a NixOS VM with the flatnix module and
a headless sway session.
[`docs/app-matrix.md`](../../docs/app-matrix.md) is the design and
reference: the checks, the verdicts, the data formats, CI and fidelity.

## What is here

| file | what |
|---|---|
| `popular.json` | Flathub's most installed apps, as `scripts/app-matrix update` fetched them (generated) |
| `apps.json` | per Flathub ID: the nixpkgs attribute, or a skip with a reason. Hints with a reason too (curated) |
| `expected.json` | per Flathub ID: the expected verdict, and for each FAIL and SKIP why (not-flatnix, environment, or a known issue with a link) (curated) |
| `vm.nix` | the VM image, `checks.<system>.vm-app-matrix` (the self-test) and `legacyPackages.<system>.appMatrix` (driver, driver script, the wrapped apps, what the planner evaluates, revisions) |
| `matrix.py` | the driver script: the per-app steps in the guest, teardown and health checks, retries in a fresh boot, the self-test |
| `appcheck.py` | runs as root in the guest: the app's processes seen from outside their sandbox |
| `appmatrix/` | the host side and the pure parts, standard library only: the command (`cli.py`, run as `scripts/app-matrix`), Flathub's ranking (`flathub.py`), the app table (`mapping.py`), the `nix` commands (`nix.py`), verdicts (`result.py`), the profile checks P1 to P4 (`profilecheck.py`, `prepare.py`), the sandbox checks X1 to X6 (`sandbox.py`), the guest's disk between apps (`disk.py`), stderr signatures, the proxy log, pixels and grants (`diag.py`), whether Flatpak's proxy would refuse a logged D-Bus call too (`flatpakbus.py`, with `lib/data/flatpak-proxy-rules.json`), the build gate (`gate.py`), shard packing (`shards.py`), the comparison with a baseline and the rendered matrix (`report.py`), the comparison with the expected verdicts (`expected.py`), the plain-words page `docs/tested-apps.md` (`testedapps.py`), the confinement figures of `scripts/app-matrix confinement` (`confinement.py`, [`docs/confinement.md`](../../docs/confinement.md)) |
| `signatures.json` | stderr patterns of toolkits and runtimes. A match is a WARN |
| `popular.schema.json`, `apps.schema.json`, `expected.schema.json`, `plan.schema.json`, `result.schema.json` | the JSON Schemas of the matrix's files |
| `fixtures/amfixture.py` | the self-test's fixture app, one mode per verdict |
| `test_appmatrix.py`, `minischema.py`, `testdata/` | unit tests on recorded inputs, with Nix and Flathub replaced by fakes ([`testdata/README.md`](testdata/README.md)) |

The weekly workflow is `.github/workflows/app-matrix.yml`. A daily one,
`.github/workflows/app-matrix-unstable.yml`, runs against the head of
nixos-unstable and compares with `expected.json`. On a pull request, adding
the label `app-matrix` runs the top 300 on the pull request's merge
commit. Remove the label and add it again for another run. The label has to
exist in the repository's labels. Its 16 VM jobs share the account's
concurrent jobs with `ci.yml`, so add it once the pull request's CI is
green. The verdicts with the cause of each failure are in
[`docs/tested-apps.md`](../../docs/tested-apps.md), and the raw tables of a run
in its `app-matrix-results` artifact.

## Which apps run when

Flathub's 300 most installed apps run every week. Ranks 301 to 1000 are split
into four quarters and each week adds one of them, so each app is tested once
in four weeks. The quarter comes from a checksum of the app's ID
(`quarter_of` in `appmatrix/flathub.py`). An app keeps it when the ranking
changes, and one that drops out of the top 300 is already in a quarter.

`scripts/app-matrix plan --quarter week` takes the quarter of this week, `1`
to `4` a certain one, `none` (the default) only the top 300. A manual start of
the workflow has the same choice. Start one at a time, because a new run
replaces the one in progress.

An app without an entry in `expected.json` is new. The report lists it with
its result, what flatnix breaks first, and the run stays green. Add an entry
once the result is understood. From then on, or after a scheduled run in which
it worked, the run is red if flatnix breaks it.

## Running

```sh
just unit-apps                          # unit tests: no network, no Nix, no VM
just test vm-app-matrix                 # the self-test in a VM (needs KVM)
just app-test gnome-calculator loupe    # a few apps, each in the VM (needs KVM)
just app-matrix-update                  # refresh popular.json, propose apps.json rows
just confinement                        # what the apps' profiles grant -> docs/confinement.md (no VM)
just tested-apps                        # expected.json in plain words -> docs/tested-apps.md (no VM)
scripts/app-matrix plan --check         # lint apps.json and expected.json against popular.json
```

`just app-test` takes Flathub IDs or nixpkgs attributes of `apps.json`. It
plans those apps, realises and wraps them on the host, boots the VM once and
writes everything to `app-matrix-out/<time>/`: per app `result.json`, the
logs and screenshots, and `report/matrix.html`. Set `FLATNIX_VM_LOCK` to a
lock file to wait for other VM runs. The whole matrix (`just app-matrix`)
takes hours on a laptop. CI runs it.

The self-test runs every fixture through the matrix's own steps and
checks the verdict each gets: PASS on Wayland and through Xwayland, WARN
for stderr signatures and for a D-Bus call that Flatpak's proxy would
allow and flatnix's refuses, PASS with a D-Bus denial that Flatpak's
proxy makes too, FAIL for a
crash (also on its retry in a fresh boot), an exit before the window, no
window, a blank window, and an app that needs X11 its profile does not
grant (the control run without flatnix then passes, so the cause is
`flatnix`). One fixture writes more to its cache than a test VM's default
disk holds and must still PASS, and a reboot must start on a new disk.

## Adding, skipping or hinting an app

`apps.json` is the only place that knows about single apps. Product code
never does. A row is one of:

- `{"attr": "<nixpkgs attribute>", "mapping": "alias" | "curated" | "guess"}`:
  `alias` when `lib/data/aliases.json` maps the package to this ID,
  `curated` (with a `why`) when a person checked it, `guess` when `update`
  proposed a name after the ID and nobody checked it yet. Check P3 fails a
  wrong row as `mapping`, never as a wrong PASS. Add `"unfree": true` to
  test an unfree package (the test builds it from the vendor's download and
  pushes nothing to a cache).
- `{"skip": "<reason>", "why": "..."}` with a reason of
  `apps.schema.json`: no nixpkgs package, opens no window, needs hardware,
  an account or the network.
- `hints` (with a `why`): `windowTimeout`, `aliveSeconds`, `args`,
  `desktopId`, `memoryMiB`.

`scripts/app-matrix plan --check` (part of `just json-lint`) checks that
every app of `popular.json` has a row and every other row is `dropped`. New
rows need a look at the package, because a short name often belongs to
another program.

## Adding a stderr signature

A signature is a toolkit's or runtime's message, never one app's: add an
`id` and a `pattern` (a Python regular expression, matched per line) to
`signatures.json`, `"context": true` if the line explains a failed start,
and a sample line to `SignatureTest.SAMPLES` in `test_appmatrix.py`.
