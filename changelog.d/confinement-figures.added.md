- `docs/confinement.md`: how confined the app matrix's apps are under
  flatnix, with the default settings and with `strictness = "narrowed"`:
  how many get the network, the whole home directory or the host, which
  sockets, devices and bus names they reach, which host-escape grants
  flatnix withholds, and the report's `CHECK` and `NOTE` lines. The
  figures come from the apps' generated profiles and report; no app is
  started. `scripts/app-matrix confinement` (`just confinement`)
  computes them again.
