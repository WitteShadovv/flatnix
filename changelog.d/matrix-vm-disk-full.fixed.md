- App matrix: a full guest disk no longer turns the rest of a shard into
  ERROR. A shard of large browser and Electron apps filled the test VM's
  default 1 GiB disk within minutes, and because the driver rebooted onto
  the same disk image, every later app failed the session's first write.
  The matrix VM now has an 8 GiB sparse disk, stores no core dumps (crashes
  are still listed), resets alice's home to its state at boot between apps
  and between an app's run and its control run, and starts every boot on
  a new disk image. A disk short of space after an app is one ERROR
  `guest-disk-full` for that app, retried in a fresh boot. The self-test
  has a fixture that writes more than the old disk held and checks that a
  reboot gets a new disk.
