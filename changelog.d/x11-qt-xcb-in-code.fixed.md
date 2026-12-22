- X11 policy: a Qt program that sets `QT_QPA_PLATFORM=xcb` in its own code
  now keeps the X11 it declared under the default `x11 = "wayland-preferred"`,
  as a wrapper that sets the variable already did. The build reads it from
  the program's read-only data (the string `QT_QPA_PLATFORM=xcb`, or
  `QT_QPA_PLATFORM` with `xcb` next to it) and counts it only for a
  program, not a library, without Qt's own platform code linked in, and
  only when Qt's xcb platform plugin is in its package or in qtbase. Zoom's
  launcher is such a program: it got no X11 by default and exited before a
  window. The report says `CHECK: X11 kept: <program> sets
  QT_QPA_PLATFORM=xcb in its own code`, and the manifest records
  `"inCode": true` (docs/wayland-only.md 2.6, docs/security-tradeoffs
  2.1).
