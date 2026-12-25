- `flatnix-permissions-diff`, the activation summary and the
  `permissions-diff` GitHub Action now count more relaxed settings as widened.
  These are `network`, `audio`, `dynamicLauncher`, `ephemeral`, `limits`, the
  app's `dconf` paths and some CLI sandbox settings. In 0.1.0 to 0.3.5 they
  showed only as changed, so `--exit-code` and `fail-on-widen` passed. A change
  that flatnix cannot judge counts as widened too
  ([docs/updates.md 2.2](docs/updates.md#22-on-activation-and-on-demand)).
