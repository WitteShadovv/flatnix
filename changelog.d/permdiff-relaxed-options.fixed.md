- `flatnix-permissions-diff`, the activation summary and the
  `permissions-diff` GitHub Action now count these relaxed settings as
  widened: `network`, `audio`, `dynamicLauncher`, `ephemeral`, `limits`,
  the app's `dconf` paths, and for CLI sandboxes the project directory,
  its root markers and one home per project. Before, they showed only as
  changed, so `--exit-code` and `fail-on-widen` passed. A change that
  flatnix cannot judge, such as an option it does not know, counts as
  widened too ([docs/updates.md 2.2](docs/updates.md#22-on-activation-and-on-demand)).
