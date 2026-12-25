- An app that needs more arguments than `bwrap` accepts now fails with the
  real reason. Before, the launcher blamed a missing display. This affects
  packages with more than about 2,900 store paths and very long command
  lines. See
  [troubleshooting](docs/troubleshooting.md#the-sandbox-needs-too-many-bwrap-arguments).
