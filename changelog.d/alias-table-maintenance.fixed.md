- Alias table: the program-name aliases `Telegram` and `spotify` are gone.
  In nixos-26.11, 64Gram, a Telegram Desktop fork that is not on Flathub,
  installs `bin/Telegram` and got Telegram's app ID, permissions and
  `~/.var/app` directory. Telegram resolves through its pname and the
  Flathub ID it ships. Spotify resolves through its pname and
  `spotify.desktop`, which `spotifywm` (Spotify with a window-class fix)
  also ships. New key `ppsspp`: nixos-unstable merged `ppsspp-qt`,
  `ppsspp-sdl` and `ppsspp-sdl-wayland` into it, and the old keys stay
  for nixos-26.11. `check-aliases` reports a key that only newer nixpkgs
  releases have (`bruno-bin`, added after nixos-26.11) as info instead of
  a warning, still warns when a newer release lacks a key that an older
  one has, and lists a program-name collision for every release that has
  it, at the worst status. The weekly database update also checks the
  alias table against current nixos-unstable, so a package that
  disappears or is renamed there shows before a `flake.lock` update.
