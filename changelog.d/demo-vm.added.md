- `nix run github:WitteShadovv/flatnix#demo-vm` boots a throwaway NixOS VM
  (`packages.<system>.demo-vm`): the template's system, logged in by
  itself into sway, with a terminal that lists what to try, GNOME
  Calculator (no file access) and GNOME Text Editor (Flathub's whole-host
  grant) sandboxed, and a fake key in `~/.ssh` to compare them with. The
  disk is a temporary copy-on-write file, deleted when the VM stops
  ([examples/demo-vm/configuration.nix](examples/demo-vm/configuration.nix)
  says what it takes). README's "Try it in a VM" now starts with it.
- The `vm-try` VM test boots that system and runs the README's commands
  (examples/demo-vm/commands.txt, which the README shows verbatim),
  checking the output the README shows, the launcher's first-start line
  included.
