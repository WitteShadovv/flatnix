- A release policy in [docs/releasing.md](docs/releasing.md): versions
  follow Semantic Versioning, starting at `v0.1.0`; a release line is
  `<major>.<minor>` with a `release-<major>.<minor>.x` branch. While the
  version is 0.x, a minor release may change options and defaults, with a
  changelog note and the deprecation mechanism, and the deprecation window
  is at least one minor release and at least one month. From 1.0 on,
  removed options and defaults that narrow or widen a sandbox need a new
  major version, and the window is at least two minor releases and at
  least three months. The move to 1.0 needs an outside security review
  and a stable option set. An opt-in feature becomes a default only after
  a release line as opt-in, VM tests, an app matrix run with it on, an
  updated trade-off entry, and a changelog note. An urgent security fix
  that narrows a sandbox, and Flathub database refreshes, may still ship
  in a patch release.
- `modules/deprecated-options.nix` refuses a `since` that is neither
  `"unreleased"` nor a version such as `"0.2.0"`
  (`eval-deprecated-options`).
