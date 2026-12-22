- A one-time notice on an app's first start (stderr, and a desktop
  notification when a notification service runs) says that the app starts
  with empty settings in `~/.var/app/<appId>` and names `flatnix-migrate`.
  An app started without a terminal that fails at start gets a desktop
  notification pointing at `flatnix doctor`, and its advice line goes to
  the journal (`journalctl -t flatnix-run`). Both are rate-limited and
  sent by the launcher on the host.
- `flatnix doctor` lists recent failed starts with the launcher's advice
  and the path of each log.
- `flatnix info`, `permissions` and `cves` take an installed app's package
  or program name as well as its app ID, and answer an unknown name with
  "did you mean <appId>?".
