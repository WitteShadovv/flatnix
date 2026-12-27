- `flatnix list`, `flatnix info` and the `flatpak` shim know the apps of
  [deferred-apps](https://github.com/WitteShadovv/deferred-apps) in recipe mode.
  After the first start they treat such an app like an installed one, so the
  autostart entry that it asked for works too. Before it `flatnix list` marks the
  app as `not-started` and `flatnix info` prints what the configuration says.
  The shim says that the app has to be started once. `flatnix cves` scans the
  apps that have started. Nothing is built or downloaded for these answers
  ([troubleshooting](docs/troubleshooting.md#inspecting-the-effective-permissions)).
