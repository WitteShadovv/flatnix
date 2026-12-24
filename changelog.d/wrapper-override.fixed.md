- A wrapper can be a module's `package`: `override`, `overrideAttrs`,
  `overrideDerivation` and the package's own variant functions
  (`withAddons`, `withPackages`, ...) override the original package and
  wrap the result again, with the same settings. Home Manager's
  `programs.firefox` with
  `package = config.security.flatnix.wrapPackage pkgs.firefox` no longer
  fails to evaluate with "attribute 'override' missing", and modules that
  check for `override` first no longer drop their settings (Firefox
  policies, Vesktop's system Vencord) for a wrapper.
- Home Manager inside NixOS: a wrapper of the NixOS module
  (`osConfig.security.flatnix.wrapPackage`) in `home.packages` is a known
  wrapper. It no longer gives the warning about packages that say they
  are flatnix wrappers, and the report lists it as already wrapped.
