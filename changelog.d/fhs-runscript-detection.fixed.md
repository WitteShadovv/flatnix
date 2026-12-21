- In FHS mode the build-time detections (X11 client and forced X11
  backend, Wayland window code, FileChooser portal client, 32-bit
  programs) search the program each launcher's runScript runs inside the
  FHS root instead of the package's bubblewrap script, which never runs in
  the sandbox. A `buildFHSEnv` package with `runScript = "/bin/<name>"`
  whose program's wrapper sets `QT_QPA_PLATFORM=xcb` (ONLYOFFICE) now
  keeps the X11 it declares under `x11 = "wayland-preferred"` and opens
  its window on a Wayland session; before, the search saw only the
  bubblewrap script, found nothing, and the app lost X11
  (wayland-only.md 2.6).
