- **`desktopComponents` defaults to `"sandboxed"`** (was
  `"unsandboxed"`; `"sandboxed"` is the new name of `"report-only"`). A package that carries desktop-component signals
  (client code of two kinds of privileged Wayland protocols, a user unit
  bound to `graphical-session.target`, or a D-Bus service for a
  session-infrastructure name such as `org.freedesktop.Notifications`) is
  now sandboxed like any other app and only reported. The package declares
  these signals itself, so with the old default any package could use
  them to run without a sandbox. The library functions (`wrapPackage`,
  `mkWrapFn`, `mkProfile`, `resolveAppId`) take the same default.
  **Migration:** after the update, read the report's new section
  `CHECK: Sandboxed: desktop components`, the build output or the
  `desktop components` line of `flatnix doctor`. A bar, launcher or
  notification daemon that no longer works there is not a built-in
  exclude: list the ones you use and trust in `security.flatnix.exclude`
  (each line names the entry, such as `exclude = [ "mybar" ]`), and they
  run unsandboxed as before. `desktopComponents = "unsandboxed"` restores
  the old behaviour for every detected component, and the modules now
  warn while it is set
  ([security-tradeoffs.md 5.1](docs/security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals)).
