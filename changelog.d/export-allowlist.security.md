- A sandboxed app's wrapper now exports only an allowlist from `etc/` and
  `share/`, modelled on Flatpak's exports: the desktop entries, D-Bus
  services, autostart entries, units and other launch points that flatnix
  rewrites, plus icons, AppStream metadata and man pages. Before, the
  wrapper exported everything a package shipped except a list of known
  host-loaded trees. Files that unsandboxed host programs read from
  `XDG_CONFIG_DIRS` and `XDG_DATA_DIRS` stayed exported: GTK settings that
  name a module to load, default-handler lists, KDE settings, portal
  preferences, compiled GSettings schemas, thumbnailers. Through these an
  app could run code or change settings outside its sandbox. Translations,
  help pages, fonts, themes and other data an app package ships are no
  longer visible to host programs; the app still sees them inside its
  sandbox. The final sweep also removes any `Exec=` line of a sandboxed
  app in `etc/` or `share/` that flatnix did not rewrite.
  ([security trade-offs 6.8](docs/security-tradeoffs/06-host-exposure.md#68-what-a-sandboxed-app-exports-to-the-host-an-allowlist))
