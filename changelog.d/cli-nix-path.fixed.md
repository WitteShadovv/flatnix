- CLI sandboxes with `allowNixDaemon` set `NIX_PATH`, so `nix-shell -p` and
  `<nixpkgs>` work inside. The value comes from the host's. Channels arrive as
  the store path they lead to, and other paths and URLs are left out. Set
  `env.NIX_PATH` to choose another value
  ([cli-sandbox.md](docs/cli-sandbox.md#the-search-path-nix_path)).
