- Host tools outside NixOS: the library's default `tools.nixStore` and
  `tools.gpgconf` were `/run/current-system/sw/bin/...`, which does not
  exist on a host without NixOS. They are now store paths from `pkgs`
  (`nix`, `gnupg`); standalone Home Manager keeps its `nix.package` and
  `programs.gpg.package` and otherwise uses `pkgs.gnupg`, so the
  `gpg-agent` socket works there. The NixOS module and Home Manager inside
  NixOS keep `/run/current-system/sw/bin`. Wrappers built by the library
  or standalone Home Manager now refer to `gnupg` (and, for the library,
  `nix`), which enlarges their closure.
- `databaseMaxAgeDays` no longer reads the clock in an impure evaluation:
  the warning compares the database with the date of the nixpkgs you build
  with, as the report already did, so a pure and an impure evaluation give
  the same result. `flatnix doctor` checks the age against the current
  date at run time. A new check, `eval-no-impure-builtins`, keeps
  `currentTime`, `getEnv` and `currentSystem` out of the modules and the
  library.
