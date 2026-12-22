- Host-escape filter: a writable Flathub grant of another app's data
  directory is no longer applied: all of them (`~/.var/app`, `~/.var`),
  one whole (`~/.var/app/<id>`), or a location in one that runs code in
  that app's home, such as Steam's client in
  `~/.var/app/com.valvesoftware.Steam` or a Flatpak browser's profile.
  The filter also covers the configuration that editors, terminals,
  multiplexers, file managers, window managers and hotkey daemons run as
  code (`~/.config/nvim`, `~/.vim`, `~/.emacs.d`, `~/.tmux.conf`,
  `~/.config/kitty` and others), Python's user site-packages
  (`~/.local/lib`) and `~/.cargo`. The list of locations is now the
  curated table `lib/data/host-exec-locations.json`. About 50 Flathub apps
  lose a grant, among them backup and Flatpak management tools
  (`~/.var/app`) and Steam tools (Steam's data directory); the report
  marks each with `CHECK`, and `apps.<name>.permissions` re-grants it
  (security-tradeoffs 4.3).
