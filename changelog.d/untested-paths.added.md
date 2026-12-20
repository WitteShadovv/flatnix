- VM tests for paths that had none: `vm-host-services` (cups and pcsc with
  real daemons, `per-app-dev-shm`, and what the USB portal enumerates for
  `--usb`/`--nousb`, next to `--device=usb`) and `vm-xorg` (X11 apps, the
  Xauthority filter and the abstract X socket with and without Landlock on
  a real Xorg server). Both run in existing CI groups.
