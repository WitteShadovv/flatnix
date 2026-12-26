- `apps.<name>` entries for
  [deferred-apps](https://github.com/WitteShadovv/deferred-apps) in recipe
  mode no longer get the warning that they match no installed package. The
  entry of an app applies if its launcher starts the app in a sandbox of the
  same configuration. "Did you mean" now names the app and not the launcher
  (`deferred-<name>`), because an entry with the launcher's name loses its
  settings. An entry that already has the launcher's name gets the warning
  with the right name. The `exclude` warning follows the same rules
  ([troubleshooting](docs/troubleshooting.md#an-entry-for-a-deferred-app)).
- An `apps.<name>` entry for an app whose launcher does not use flatnix gets
  a warning of its own that says so and what to do.
- `flatnix-permissions-diff` reports a removed sandbox for an app that a
  launcher now starts without one. Before, the app looked uninstalled.
- The warning about configuration files that a sandboxed app does not read
  covers the apps of deferred-apps in recipe mode. It no longer names a
  launcher that starts its app without flatnix.
