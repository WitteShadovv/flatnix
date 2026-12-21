- Docs: Zoom (`zoom-us`) is documented as an app that needs X11 under the
  default X11 policy. Its launcher picks Qt's `xcb` platform in its own
  code, so without X11 it exits before a window. The fix is
  `apps.zoom.x11 = "flatpak"`; the broader `fhs.x11 = "declared"` covers
  every FHS-mode app ([Apps that need X11](docs/apps.md#apps-that-need-x11)).
  `tests/apps/expected.json` records the reason.
