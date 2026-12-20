- The build report has a `NOTE` line for apps with `apps.<name>.ephemeral`
  or `apps.<name>.limits`, and `flatnix-run --show-permissions` ends with
  `# Ephemeral:` and `# Resource limits:` comments for them (the output
  stays a keyfile).
- The `vm-electron` subtest "a stale SingletonLock does not block the next
  start" fails again when the restarted app's window never appears in
  sway, now that the wait for the killed instance's window makes it
  stable.
