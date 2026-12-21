- Fuzz targets for the X11 (Xauthority, `DISPLAY`, `/proc/net/tcp`),
  `PULSE_SERVER`, Qt plugin metadata and configuration, and permissions
  manifest parsers, and property tests on random mutations for
  mkprofile's ELF and metainfo readers. A pull request that changes the
  launcher runs every fuzz target for a few seconds
  (`launcher/fuzz/README.md`).
