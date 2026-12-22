- Host-escape grants: file managers whose D-Bus API copies, moves or runs
  any file (Nautilus, Nemo, Thunar) and terminals whose D-Bus API runs
  commands (GNOME Terminal, Konsole, Yakuake, Ptyxis, GNOME Console,
  xfce4-terminal, Guake, Tilix) join the escape bus names, which Flathub
  grants no longer reach and block notifications never suggest. An entry
  now also covers its KDBusService instance names `<name>-<pid>`
  (Konsole's default). Filesystem grants of the raw session-bus, Wayland
  and accessibility-bus sockets (`xdg-run/bus`, `xdg-run/wayland-*`,
  `xdg-run/at-spi`, any mode) are dropped from the Flathub layer like
  `--socket=session-bus`. Affected in the current database: 4 apps.
- A grant of `org.freedesktop.FileManager1` reaches only
  `/org/freedesktop/FileManager1`: Nautilus, Nemo and Thunar serve it on
  the connection that also carries their file operations.
- No layer may own a name in `org.freedesktop.portal.*`,
  `org.freedesktop.impl.portal.*` or `org.a11y.Bus` (or an app ID whose
  implicit own covers one), and the launcher binds the document portal
  only when its mount point is the user's own FUSE mount at
  `$XDG_RUNTIME_DIR/doc`, and proxies the accessibility bus only at
  at-spi-bus-launcher's socket in `$XDG_RUNTIME_DIR/at-spi`.
