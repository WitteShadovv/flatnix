- Fonts: apps now see the fonts that Home Manager installs in your profile
  (`~/.nix-profile/share/fonts`, `/etc/profiles/per-user/<user>/share/fonts`)
  and, on other distributions, the system fonts in `/usr/share/fonts` and
  `/usr/local/share/fonts` and the system font cache, at Flatpak's
  `/run/host/fonts` paths. Before, these fonts were missing, and an app on
  another distribution with standalone Home Manager could show boxes or
  blank text. The font package names of your profiles are now visible to
  apps ([security-tradeoffs 6.10](docs/security-tradeoffs/06-host-exposure.md#610-host-fonts-system-fonts-and-your-nix-profiles-fonts)).
- Locale: `LOCALE_ARCHIVE_2_27` and `LOCALE_ARCHIVE_2_11` reach the app
  like `LOCALE_ARCHIVE`. Home Manager on other distributions sets only
  `LOCALE_ARCHIVE_2_27`, so apps fell back to the C locale there.
- Wayland: when the compositor offers a security context but setting it
  up fails, the launcher now warns with the reason (it was a debug line),
  and the failed-start notice names it instead of blaming the app's
  grants. What the app gets is unchanged: no Wayland socket, as in
  Flatpak.
