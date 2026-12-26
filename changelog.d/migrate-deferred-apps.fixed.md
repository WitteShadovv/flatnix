- `flatnix-migrate` knows the apps of
  [deferred-apps](https://github.com/WitteShadovv/deferred-apps) in recipe mode by
  app ID, package and program name, and `--list` shows them. After the first start
  the same checks apply as for an installed app. Before it the message says to start
  the app once, and no longer that no such app is installed. Nothing is built or
  downloaded for it
  ([configuration](docs/configuration.md#choosing-the-app-and-the-paths)).
