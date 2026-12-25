- The check for a link in the way of Flatpak's directory now covers two more
  cases. One is a directory that belongs to you but has no write permission,
  since an app could change that. The other is a second read-write grant outside
  your home, next to a grant of your whole home. In 0.3.6 an app could replace
  the link there.
- A grant such as `xdg-music` no longer counts as a grant of your whole home if
  `user-dirs.dirs` sets it to `$HOME`. In 0.3.6 `xdg-data` stayed read-write
  next to it, and an app could replace a link at `~/.local/share/flatpak`.
- Flatpak's directory is now also hidden if a link to it has `..` in its target
  and passes another link before that. In 0.3.6 such a directory stayed visible.
- The same limits now apply if Flatpak's directory is missing and flatnix cannot
  create it. They also apply if the app could replace a directory above it that
  belongs to another user, or one that a link leaves again with `..`. The
  message says what to do.
