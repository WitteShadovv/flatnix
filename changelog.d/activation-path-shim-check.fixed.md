- Standalone Home Manager: the activation warning that the systemd user
  manager's `PATH` has no `flatpak`, or a `flatpak` that is not flatnix's
  shim, never showed with `stateVersion` 22.11 or later. Home Manager's
  activation `PATH` has no `systemctl`, and the check looked it up there and
  silently skipped itself. It now uses nixpkgs' `systemctl`. A new check,
  `activation-commands`, fails on any command in flatnix's activation
  snippets that the activation `PATH` of the pinned Home Manager or nixpkgs
  does not have.
