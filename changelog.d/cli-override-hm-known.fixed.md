- A CLI sandbox wrapper (`lib.wrapCli`) can be a module's `package`:
  `override`, `overrideAttrs` and `overrideDerivation` override the
  original package and wrap the result again with the same entry. A
  module that calls `package.override` no longer fails to evaluate with
  "attribute 'override' missing", and never gets the plain tool.
  `lib.lowPrio` and `lib.setPrio` on such a wrapper keep the priority.
- NixOS with Home Manager: a wrapper of a user's Home Manager module
  (`config.home-manager.users.<name>.security.flatnix.wrapPackage`) in
  `environment.systemPackages` is a known wrapper. It no longer gives the
  warning about packages that say they are flatnix wrappers, and the
  report lists it as already wrapped.
