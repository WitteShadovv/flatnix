- Host theming in an ephemeral run no longer resolves the real
  `~/.var/app/<appId>/config` on the host: the toolkit configuration is
  mounted over the run's own, fresh `config` directory. Before, a real
  `config` that was a link sent the read-only mounts to wherever it
  pointed.
- `flatnix doctor` reads whether Spawn gave way to a system Flatpak from a
  structured field of the report (`spawn.yielded`, the new read-only
  option `security.flatnix.spawn.yielded`) instead of matching the text of
  the `Spawn:` line.
