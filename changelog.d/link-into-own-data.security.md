- An app can no longer read or change Flatpak's directory, flatnix's override files
  or the data of cli tools through a link that leads into the app's own data
  directory. Before, it could give itself more access that way. You are affected
  only if one of these directories is such a link. An app no longer starts if the
  link leads to its whole data directory or to `data` or `config` in it. The
  message names the link to remove.
- Apps can no longer read these directories if a link to them leads into your font,
  icon or theme directories. If the link leads to a whole font, icon or theme
  directory, apps do not get that one and the launcher prints a warning.
