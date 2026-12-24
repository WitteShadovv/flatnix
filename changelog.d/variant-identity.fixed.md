- A passthru variant of a wrapper with another name, such as
  `anki-with-addons` from Home Manager's `programs.anki` with
  `package = config.security.flatnix.wrapPackage pkgs.anki`, is known as
  the configuration's own wrapper. Evaluation no longer warns that it is a
  flatnix wrapper the configuration did not make (a report `CHECK`), or
  that `apps.anki` matches no package. The settings of `apps.anki` already
  applied to the variant. A variant is known only when wrapping its
  original with those settings gives the same derivation, so a package
  cannot claim to be one.
- The warning that a Home Manager `apps.<key>` entry drops NixOS settings
  now also names lost scalars (`network = "no-lan"`, `appId`, ...) when
  the Home Manager entry is wrapped in `mkIf`, `mkMerge` or `mkForce`.
