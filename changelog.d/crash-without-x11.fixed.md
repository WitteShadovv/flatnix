- The hint after a failed start no longer says that an app had no display when
  it had an X11 display.
- An app whose own permissions have `fallback-x11` gets a hint that helps when
  it needs X11 on Wayland. `x11 = "flatpak"` alone changes nothing for it.
  (apps.md, "Apps that need X11")
