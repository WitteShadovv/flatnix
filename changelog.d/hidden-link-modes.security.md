- The check for a link in the way of Flatpak's directory now covers two more
  cases. One is a directory that belongs to you but has no write permission,
  since an app could change that. The other is a second read-write grant outside
  your home, next to a grant of your whole home. In 0.3.6 an app could replace
  the link there.
- A grant such as `xdg-music` no longer counts as a grant of your whole home if
  `user-dirs.dirs` sets it to `$HOME`. In 0.3.6 `xdg-data` stayed read-write
  next to it, and an app could replace a link at `~/.local/share/flatpak`.
