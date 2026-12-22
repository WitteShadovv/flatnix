- Host-escape bus names: Terminator (`net.tenshu.Terminator2`, also its
  per-display `<name><MD5 hex>` name) and elementary Terminal
  (`io.elementary.terminal`) run commands for their caller; Dolphin
  (`org.kde.dolphin`) and Kate (`org.kde.kate`) embed Konsole's terminal
  part, whose sessions serve `runCommand` on the app's own connection.
  No Flathub app loses a grant.
- A sandboxed app's wrapper exports only icon images in `share/icons`:
  no `index.theme` (which could change the host's default icon or cursor
  theme), cursor theme or icon cache. Its `libexec/` is no longer
  exported (NixOS puts `<profile>/libexec` on `LIBEXEC_PATH`).
- Documented: on GNOME, `org.freedesktop.FileManager1` `ShowFolders` and
  `ShowItems` can make Nautilus extract an archive the app names, outside
  the sandbox (security-tradeoffs 4.9).
