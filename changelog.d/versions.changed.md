- The version of every component (the launcher, `flatnix-mkprofile`,
  `flatnix-migrate`, `flatnix-seccomp-gen`) is the project's version, read
  from one file, `VERSION`; `just hygiene` and the flake check
  `eval-versions` fail when a copy differs. Release notes are printed by
  `just release-notes <version>`, with links to the documentation of the
  released tag ([docs/releasing.md](docs/releasing.md#11-version-numbers)).
