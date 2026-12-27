- An app can no longer read or change Flatpak's directory, flatnix's override files
  or the data of cli tools through a link that leads into the app's own data
  directory. Before, it could give itself more access that way. You are affected
  only if one of these directories is such a link. An app does not start if the
  link leads to its whole data directory or to `data` or `config` in it. It also
  does not start if it could replace a part of the path. The message names the
  link to remove. If the link leads to another directory in the app's data, the
  app sees that one empty and what it saves there is gone when it exits. Apps
  that can write your whole home start with a warning and may still reach the
  directory. An `extraBinds` entry of yours can still show the data of cli tools
  through such a link.
- Apps can no longer read these directories if a link to them leads into your font,
  icon or theme directories. If the link leads to a whole font, icon or theme
  directory, apps do not get that one and the launcher prints a warning.
- The launcher opens the directories in a read-write `extraBinds` entry when it
  checks them. Before, an app could easily get another directory of yours if a
  program replaced one in the entry during the start. You are affected only if the
  entry holds a directory that flatnix hides, such as Flatpak's.
