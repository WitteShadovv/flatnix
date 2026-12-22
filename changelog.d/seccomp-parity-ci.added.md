- CI now compares the 16 Flatpak seccomp filters byte for byte with the
  ones nixpkgs' own `flatpak run` hands to bubblewrap, built with the same
  libseccomp, on x86_64 and aarch64 (check `seccomp-flatpak-parity`). A
  flatpak or libseccomp update that makes them differ fails CI and names
  each filter that differs. Before, this comparison was a manual script
  that had been run once, on x86_64. `seccomp/README.md` describes what is
  compared and how.
