- The Nix library refuses more misspelled names: arguments of `wrapCli`,
  settings of `mkWrapFn`, fields of bind entries, and names in `options`,
  `tools`, `hostClosures`, `fhs` and `chromiumSandboxDefaults`. Before, a typo
  could leave more access. With `readonly` instead of `readOnly` in a bind of
  `wrapCli` the listed paths stayed writable. NixOS and Home Manager options
  already refused such names
  ([interfaces](docs/interfaces.md#4-nix-library-libdefaultnix)).
