- Runtime override files can no longer grant names on the accessibility bus.
  Flatpak ignores the `[Accessibility Bus Policy]` section in override files too.
  0.1.0 to 0.3.5 are affected, but only with `runtimeOverrides = true`. To give an
  app a name on that bus, add `--a11y-own-name=<name>` to
  `apps.<name>.permissions`.
