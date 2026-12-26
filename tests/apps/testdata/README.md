# App matrix test data

Recorded inputs of `tests/apps/test_appmatrix.py`. Each one is real output
of the tool named, so a change in its format shows up as a failing unit
test rather than as wrong verdicts in a run.

| file | what |
|---|---|
| `dry-run-<app>.txt` | `nix build --dry-run` of the flatnix wrapper of nixpkgs' `<app>` (`flatnix.lib.wrapPackage` with the flake's locked nixpkgs and `allowUnfree`), stderr as Nix prints it. The lists depend on what the local store held at the time: flatnix's own packages were not built yet, so they are listed too. |
| `show-<app>.json` | `nix derivation show` of the derivations in `dry-run-<app>.txt`, reduced to the fields the build gate reads: `name`, `outputs`, and from `env` or `structuredAttrs` only `preferLocalBuild`, `allowSubstitutes`, `requiredSystemFeatures` and `stdenv`. |
| `proxy-log-recorded.txt` | `xdg-dbus-proxy --log` output (the stdout of a flatnix-run started with `FLATNIX_LOG_DBUS=session,system,a11y`) of the self-test's `dbus` fixture, which calls `org.flatnix.HostSecret`. |
| `proxy-log-synthetic.txt` | a hand-written log with the line forms the parser must also handle: a denied call, a hidden call twice, a denied broadcast signal. |
| `flathub-db.json` | A made-up Flathub database with one entry, in the format of `db/flathub-permissions.json`. |
| `permissions-diff.json` | `flatnix-permissions-diff --json` between gnome-calculator's Flathub entry and its profile wrapped with `--socket=pulseaudio` and `--unshare=network` (check P4). |
| `examples/*.json` | one valid document per schema of `tests/apps/` except `expected.schema.json` (`just json-lint` checks them with check-jsonschema, the unit tests with `tests/apps/minischema.py`). |

To record a dry run again:

```sh
nix build --dry-run --impure --expr 'let
  f = builtins.getFlake "path:'"$PWD"'";
  pkgs = import f.inputs.nixpkgs { system = "x86_64-linux"; config.allowUnfree = true; };
in f.lib.wrapPackage { inherit pkgs; package = pkgs.spotify; }' 2> dry-run-spotify.txt
```
