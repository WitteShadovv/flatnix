- `security.flatnix.fhs.x11`, off by default (`"policy"`): with
  `"declared"`, apps in FHS mode (`buildFHSEnv` packages) that declare
  Wayland and X11 keep their X11 under `x11 = "wayland-preferred"`, as with
  `apps.<name>.x11 = "flatpak"` for each of them. It never adds X11, and
  per-app `x11`, a global `deny` and non-FHS apps are unaffected. The
  report marks each such app with `CHECK: X11 kept (fhs.x11 = declared)`.
  See [security trade-off 2.4](docs/security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11).
