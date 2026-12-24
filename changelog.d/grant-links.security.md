- flatnix followed symbolic links on granted paths even when the app could
  have made them. In 0.1.0 to 0.3.4 an app with certain combinations of
  grants could get access to files you did not grant. Update and restart
  your apps.
- **A grant can stop working** if it leads through a link of yours in a
  directory that the app can write. The same goes for a link into another
  app's data. It also goes for `xdg-documents` and the other user
  directories if you moved them and the app can write `user-dirs.dirs`. The
  app starts without the grant and the launcher prints a warning. If the
  link is yours, grant its target instead. If it is not, delete it. See
  [Links on granted paths](docs/security-tradeoffs/06-host-exposure.md#611-links-on-granted-paths).
- `extraBinds` and cli `binds` follow the same rule. If a source is such
  a link, the app does not start. Use the target as the source.
- Grants and binds are now mounted from the file that was checked. Before,
  the path could change between the check and the mount.
- A link on a granted path no longer brings the host's system or a Nix
  profile into the sandbox.
- The launcher escapes control characters in its messages. A file name can
  no longer change what your terminal shows.
- Heroic gets a grant for `~/.local/share/Steam`, where Steam keeps its
  library.
