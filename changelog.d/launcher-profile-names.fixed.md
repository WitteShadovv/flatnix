- Several desktop entries that start the same sandboxed app (for example
  two Home Manager `xdg.desktopEntries` with different arguments) no
  longer make `home-manager-path` fail with "two given paths contain a
  conflicting subpath: …/share/flatnix/<appId>.profile.json". A launcher
  entry that takes an app's identity now ships its profile and closure as
  `share/flatnix/<appId>@<desktop ID>.profile.json` and `.closure`. Next to
  the app itself, Home Manager's `hiPrio` had also let an entry's profile
  silently replace the app's own one in the profile directory, which the
  app index, `flatnix info` and the permission manifest read. `flatnix
  info <appId>` and the app index use the launcher entries' profiles when
  the app has none of its own and they all hold the same sandbox; the
  permission manifest lists an entry with another sandbox than the app's
  apart.
