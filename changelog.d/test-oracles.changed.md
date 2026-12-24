- Tests that could pass without testing anything now prove their oracle.
  `proxy-flatpak-oracle` runs nixpkgs' real `flatpak run` on synthetic apps
  and holds `proxy-parity`'s port of Flatpak's D-Bus proxy rules to the
  argv Flatpak gives. The probe's Flatpak captures fail `probe-compare`
  once they are older than the previous release line.
  `eval-previous-release` evaluates the previous release's flake template
  against this flatnix; 0.4's one-package-per-app-ID change fails there
  with its own message only.
- The app matrix's `expected.json` can mark an app `flaky`, with its
  evidence. A worse run of such an app is listed, and fails neither the
  comparison with the file nor the one with the baseline. RetroArch is
  marked, from the crash that `docs/app-matrix-results.md` records.
- Test helpers: `unit_stopped` no longer takes a misspelled unit for a
  stopped one. The Home Manager stub's `home.file` defaults `target` to
  the attribute name, as Home Manager does. The PipeWire checks of
  vm-userns and vm-sockets show that the host has `pipewire-0-manager`.
