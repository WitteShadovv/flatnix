- The sound, print, ssh-agent, pcscd and gpg-agent sockets are checked
  before they are bound: a symlink in their place is refused (an app
  with a writable `xdg-run/keyring`, `xdg-run/gnupg` or `xdg-run/pulse`
  could plant one pointing at the session bus), the file must be a
  socket owned by the user or root, and it is bound by file descriptor.
  A socket named by a client configuration in the home directory
  (`~/.config/pulse/client.conf` and its includes, the legacy `~/.pulse`
  runtime link, `~/.cups/client.conf`) must also be in
  `$XDG_RUNTIME_DIR/pulse`, `/run/pulse` or `/run/cups`; otherwise the
  launcher warns and binds the default socket. Before, as under Flatpak,
  an app that could write those files or directories could choose the
  socket other apps received. `.include` is bounded. Writable Flathub
  grants of `xdg-config/pulse`, `xdg-config/user-dirs.dirs`, `~/.pulse`
  and `~/.cups` are dropped as host-escape grants, and writable Flathub
  grants of `xdg-run/keyring`, `xdg-run/gnupg` and `xdg-run/pulse` are
  kept read-only (about 35 apps) (security-tradeoffs.md 6.8).
