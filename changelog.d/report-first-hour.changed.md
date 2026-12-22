- The build report (`system.build.flatnixReport`, `home.flatnixReport`)
  now opens with the summary line, then `Likely not to start: <keys>` (the
  apps with a `CHECK` that says they may not start or show no window, or
  `none`), then the Spawn line, which now says what Spawn is:
  `Spawn (apps starting sandboxed helper processes): <status>`.
- `CHECK` is kept for what may stop an app working or is weaker than under
  Flatpak; what is the same as under Flatpak or only possible is now a
  `NOTE` (for example kept X11, no Landlock scoping, Spawn access `all`,
  the DynamicLauncher portal while the shim is on). `host` and
  `host-root` grants stay a `CHECK`: the app is not meaningfully
  sandboxed. Packages
  with only `NOTE` lines no longer count as needing a look
  (docs/troubleshooting.md, "What the report looks like").
- Every `CHECK` and `NOTE` line names the concrete `apps.<key>` of its app
  instead of the placeholder `apps.<name>`.
- A package whose programs are only small shell scripts that hand their
  target to `xdg-open` or `$BROWSER`, such as NixOS's `nixos-help`, gets a
  `NOTE` instead of the unknown app's `CHECK`, so a stock NixOS system's
  report has no `CHECK`.
