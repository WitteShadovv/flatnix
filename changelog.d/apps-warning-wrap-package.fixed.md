- The warning about `apps.<name>` entries that match no installed package
  no longer says that they have no effect: such an entry applies to a
  package that the configuration wraps with
  `security.flatnix.wrapPackage` in a script or a unit. Where evaluation
  can see that wrapper, there is no warning. An entry for a package in
  `services.dbus.packages` or `systemd.packages` no longer warns either.
  The warning about unmatched `exclude` entries is corrected the same way,
  and it no longer appears for an entry that acknowledges a program started
  by its store path
  ([troubleshooting](docs/troubleshooting.md#an-apps-or-exclude-entry-matches-no-installed-package)).
- The "did you mean" names of both warnings leave out scripts and other
  packages built around the named app (a script `start-foo` for `foo`).
