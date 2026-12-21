- Tests: `vm-host-services` drives the USB portal's `AcquireDevices`
  end to end through xdg-desktop-portal, with a stand-in backend for the
  consent step. An approved app gets a read-only fd on the emulated
  device; a refused one, one asking for writable access the user does not
  have, and apps whose `--usb` lists do not cover the device get none. A second
  app with the same list does not inherit another app's approval.
