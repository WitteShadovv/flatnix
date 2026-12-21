- A release policy in [docs/releasing.md](docs/releasing.md): versions
  follow Semantic Versioning, starting at `v1.0.0`; a release line is
  `<major>.<minor>` with a `release-<major>.<minor>.x` branch; removed
  options and defaults that narrow or widen a sandbox need a new major
  version; the deprecation window is at least two minor releases and at
  least three months; and an opt-in feature becomes a default only after
  a release line as opt-in, VM tests, an app matrix run with it on, an
  updated trade-off entry, and a changelog note. An urgent security fix
  that narrows a sandbox, and Flathub database refreshes, may still ship
  in a patch release.
- `modules/deprecated-options.nix` refuses a `since` that is neither
  `"unreleased"` nor a version such as `"1.2.0"`
  (`eval-deprecated-options`).
