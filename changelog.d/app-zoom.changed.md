- Docs: Zoom (`zoom-us`) is documented as an app that needs X11 under the
  default X11 policy. Its launcher picks Qt's `xcb` platform in its own
  code, so without X11 it exits before a window;
  `apps."us.zoom.Zoom".x11 = "flatpak"` or `fhs.x11 = "declared"` lets it
  open its window ([Apps that need X11](docs/apps.md#apps-that-need-x11)).
  `tests/apps/expected.json` records the reason.
