- An `extraBinds` or CLI `binds` entry for a directory above
  `~/.local/share/flatpak`, such as `~/.local/share`, now shows that directory
  empty. In 0.1.0 to 0.3.5 an app with such a read-write bind could change the
  portal permissions of all your apps. If an app needs the directory, bind
  `~/.local/share/flatpak` itself.
- flatnix can only hide a directory, and not a symbolic link. This matters if
  `~/.local/share/flatpak` or a directory above it is a link. A read-write bind
  that holds the link is now refused, and a read-write filesystem grant becomes
  read-only. The message says how to use a bind mount instead. A grant of your
  whole home stays read-write with a warning. The same holds for
  `~/.local/share/flatnix/overrides`.
- The Flatpak directory in `$XDG_DATA_HOME` stays hidden when
  `$FLATPAK_USER_DIR` names another one.
