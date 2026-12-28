- The launcher and `flatnix-migrate` read only the system's configuration in
  `/etc/nix` when they ask Nix for store paths. `NIX_CONF_DIR` of the session has no
  effect there, as `NIX_CONFIG` and the user's `nix.conf` had none before.
