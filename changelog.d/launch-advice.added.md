- When an app fails within 10 seconds of its start (a non-zero status or a
  crash signal), the launcher names the likely cause and the setting to try
  where generic signals point to one (SIGSYS without the multiarch filter,
  status 126 or 127, a prebuilt program's loader or `#!` interpreter outside
  the store, no X11 display), and keeps its own messages of that start, debug
  lines included, in `$XDG_RUNTIME_DIR/.flatnix/last-failure/<appId>.log`
  (mode 0600, at most 256 KiB) for bug reports. See
  [troubleshooting.md](docs/troubleshooting.md#when-an-app-fails-at-start).
