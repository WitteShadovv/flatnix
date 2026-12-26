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
- A cli tool no longer starts in a project if `~/.local/share/flatpak` or
  `~/.local/share/flatnix/overrides` is a link to a missing directory there. In
  0.3.6 the tool could create the directory and give other apps more access. If
  you have such a link, check the files that it leads to.
- Links to `~/.var/app` and `~/.var/cli` are now checked like those to Flatpak's
  directory. A grant that could replace one becomes read-only. In 0.3.6 an app
  could direct the data of other apps to a directory of its own. If you share
  your whole home and `~/.var` is a link, you now see a warning.
- `~/.var/cli` is now also hidden from GUI apps if it is a link to a directory
  that they can access. This and `~/.var/app` also stay hidden where a grant such
  as `xdg-data/foo` is mounted a second time in the app's own directory. In 0.3.6
  an app could read and change the data of others there.
- A cli tool no longer starts in a project that `~/.var/app` leads into. In 0.3.6
  it could read and change the data of your apps.
- `$FLATPAK_USER_DIR` now stays hidden if `~/.local/share/flatpak` leads to a
  directory in it. In 0.3.6 an app with access to the disk could write there.
- A `:create` grant no longer leaves Flatpak's directory to the app if a link
  leads to a missing directory in it. A link to a name that is not UTF-8 makes
  the grant read-only. A grant through a link with `..` is now checked at the
  directory that the app gets.
