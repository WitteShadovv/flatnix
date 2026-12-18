# The app matrix

Tests whether Flathub's most installed apps start and run under flatnix,
each in a NixOS VM with the flatnix module and a headless sway session.
[`docs/app-matrix.md`](../../docs/app-matrix.md) is the design and
reference: the checks, the verdicts, the data formats, CI and fidelity.

## What is here

| file | what |
|---|---|
| `vm.nix` | the VM image; `checks.<system>.vm-app-matrix` (the self-test) and `legacyPackages.<system>.appMatrix` (driver, driver script, revisions) |
| `matrix.py` | the driver script: the per-app steps in the guest, teardown and health checks, retries in a fresh boot, the self-test |
| `appcheck.py` | runs as root in the guest: the app's processes seen from outside their sandbox |
| `appmatrix/` | the host-side and pure parts, standard library only: verdicts (`result.py`), the profile checks P1 to P4 (`profilecheck.py`, `prepare.py`), the sandbox checks X1 to X6 (`sandbox.py`), stderr signatures, the proxy log, pixels and grants (`diag.py`), the build gate (`gate.py`), shard packing (`shards.py`), the comparison with a baseline (`report.py`) |
| `signatures.json` | stderr patterns of toolkits and runtimes; a match is a WARN |
| `popular.schema.json`, `apps.schema.json`, `plan.schema.json`, `result.schema.json` | the JSON Schemas of the matrix's files |
| `fixtures/amfixture.py` | the self-test's fixture app, one mode per verdict |
| `test_appmatrix.py`, `minischema.py`, `testdata/` | unit tests on recorded inputs ([`testdata/README.md`](testdata/README.md)) |

The command that plans and runs the matrix (`scripts/app-matrix`), the
app tables (`popular.json`, `apps.json`) and the weekly workflow are not
in the tree yet; `docs/app-matrix.md` specifies them.

## Running

```sh
just unit-apps             # unit tests: no network, no Nix, no VM
just test vm-app-matrix    # the self-test in a VM (needs KVM)
```

The self-test runs every fixture through the matrix's own steps and
checks the verdict each gets: PASS on Wayland and through Xwayland, WARN
for stderr signatures and for a D-Bus call the proxy hides, FAIL for a
crash (also on its retry in a fresh boot), an exit before the window, no
window, a blank window, and an app that needs X11 its profile does not
grant (the control run without flatnix then passes, so the cause is
`flatnix`).

## Adding a stderr signature

A signature is a toolkit's or runtime's message, never one app's: add an
`id` and a `pattern` (a Python regular expression, matched per line) to
`signatures.json`, `"context": true` if the line explains a failed start,
and a sample line to `SignatureTest.SAMPLES` in `test_appmatrix.py`.
