- Sound and print sockets named by a client configuration in the home
  directory (`~/.config/pulse/client.conf` and its includes, the legacy
  `~/.pulse` runtime link, `~/.cups/client.conf`) are bound only if they
  are the user's or root's sockets in `$XDG_RUNTIME_DIR/pulse`,
  `/run/pulse` or `/run/cups`; otherwise the launcher warns and binds
  the default socket. Before, as under Flatpak, an app that could write
  those files could choose the socket other apps received. Every host
  socket (sound, print, ssh agent, pcscd) is now checked for type and
  owner and bound by file descriptor, `.include` is bounded, and
  writable Flathub grants of `xdg-config/pulse`, `~/.pulse` and `~/.cups`
  are dropped as host-escape grants (security-tradeoffs.md 6.8).
