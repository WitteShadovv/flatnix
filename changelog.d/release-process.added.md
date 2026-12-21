- Rolling back an update: the whole generation, the flatnix input, or one
  app ([docs/updates.md](docs/updates.md#4-rolling-back)).
- An option deprecation policy: a renamed option keeps working with a
  warning, and an option whose feature is gone is still accepted with a
  warning, for its deprecation window (while the version is 0.x at least
  one minor release and at least one month; from 1.0 on at least two
  minor releases and at least three months, whichever is longer) before
  it becomes an error. The list is
  `modules/deprecated-options.json`, checked by `eval-deprecated-options`
  ([CONTRIBUTING.md](CONTRIBUTING.md#deprecating-options)).
- `scripts/check-reproducible` (`just reproducible`) builds a wrapper and
  its flatnix inputs a second time and fails if an output differs; CI runs
  it ([docs/releasing.md](docs/releasing.md)), which also describes release
  branches, tags and what a release must pass.
