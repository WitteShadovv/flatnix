- A package that is only a link to another package now runs in the sandbox. An
  overlay that runs `ln -s ${pkgs.firefox} $out` makes one. In 0.1.0 to 0.3.5
  such an app ran without a sandbox, and flatnix gave no warning. If the link
  leads to nothing in the Nix store, the build now stops and says so.
