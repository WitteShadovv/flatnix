- An evaluation warning for configuration files that Home Manager
  (`programs.*`, `xdg.configFile`, `home.file`) or NixOS (`environment.etc`,
  such as `programs.chromium.extraOpts`) writes for a sandboxed app where the
  app does not read them (its configuration is under `~/.var/app/<appId>`
  and its `/etc` is the sandbox's own). Files are matched by the app's names,
  not by a list of programs; a read-only grant of the file silences it, and
  `warnIgnoredConfig = false` turns it off
  ([trade-off 4.19](docs/security-tradeoffs/04-identity-permissions-and-data.md#419-configuration-written-outside-the-sandbox-is-not-read)).
- Inside NixOS, an evaluation warning when a Home Manager `apps.<key>` entry
  replaces a NixOS entry and drops its settings, such as a
  `--nofilesystem=home` narrowing; it names the key and each lost setting
  ([trade-off 4.20](docs/security-tradeoffs/04-identity-permissions-and-data.md#420-home-manager-apps-entries-replace-nixos-ones)).
