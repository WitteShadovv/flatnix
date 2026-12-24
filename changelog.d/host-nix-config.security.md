- The launcher's `nix-store -qR` fallback for host store paths not in
  `/etc/flatnix/host.json` read the user's nix configuration
  (`~/.config/nix/nix.conf`, `$XDG_CONFIG_DIRS`, `NIX_CONFIG`) outside the
  sandbox. An app with write access to `~/.config/nix` (a `home` or
  `xdg-config` grant) could change what that command loads at the next
  launch. It now reads the system configuration only. Commands the user
  starts (`flatnix run`, `flatnix cves`) still read the user's
  configuration, as nix does.
- Writable grants of Nix's configuration and user profiles
  (`xdg-config/nix`, `xdg-config/nixpkgs`, `xdg-config/home-manager`,
  `~/.nix-profile`, `~/.local/state/nix`, `~/.nix-defexpr`, `~/.nix-channels`,
  `~/.nixpkgs`)
  now count as locations whose contents host programs run, and are dropped
  like `xdg-config/systemd` or `~/.bashrc`
  ([docs/security-tradeoffs/04-identity-permissions-and-data.md 4.3](docs/security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
