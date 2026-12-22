- App matrix: a full guest disk no longer turns the rest of a shard into
  ERROR. A shard of large browser and Electron apps filled the test VM's
  default 1 GiB disk within minutes, and because the driver rebooted onto
  the same disk image, every later app failed the session's first write.
  The matrix VM now has an 8 GiB sparse disk, stores no core dumps (crashes
  are still listed), resets alice's home to its state at boot between apps
  and between an app's run and its control run, and starts every boot on
  a new disk image. A disk short of space after an app is one ERROR
  `guest-disk-full` for that app, retried in a fresh boot; a FAIL already
  recorded, a sandbox violation above all, stays a FAIL. The self-test
  has a fixture that writes more than the old disk held and checks that a
  reboot gets a new disk.
- App matrix: `scripts/app-matrix run` keeps the test driver's state, with
  the guest's disk image, in a new directory under `--vm-dir` (default
  `/var/tmp`) and removes it afterwards. The driver would use
  `XDG_RUNTIME_DIR`, on a desktop a tmpfs of a few GiB, where the guest
  got I/O errors once its disk grew past that.
- App matrix: flatnix-run's notice of an app's first start is no longer
  a `stderr` warning of the app. Every app of a run starts with an empty
  `~/.var/app/<id>`, so the notice would have made every app WARN.
