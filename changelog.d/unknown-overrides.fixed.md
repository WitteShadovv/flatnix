- The Nix library refuses a misspelled option in `overrides` and a misspelled
  argument of `mkProfile`, and suggests the right name. Before,
  `overrides.swayimg.netwrok = "no-lan"` was ignored and the app kept the host's
  network. `security.flatnix.apps` already refused such names
  ([interfaces](docs/interfaces.md#4-nix-library-libdefaultnix)).
