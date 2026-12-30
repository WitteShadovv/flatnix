- The launcher warns when an app does not get `xdg-download` or another user
  directory that it may write to. What the app saves there is lost when it
  closes. This happens when `~/.config/user-dirs.dirs` does not name the
  directory, it does not exist or flatnix does not share it. A directory that you
  turned off is not reported. Before nothing was said, as under Flatpak. The
  message says what to do. It is on stderr at every start and once per login in a
  desktop notification. `flatnix info` and `flatnix doctor` show it too. What the
  app gets has not changed
  ([troubleshooting](docs/troubleshooting.md#saved-files-are-gone)).
