- App matrix: the expected verdicts of PPSSPP, ProtonUp-Qt and OrcaSlicer
  are WARN instead of FAIL, as a targeted run on `development` shows
  (the fixes were the SDL X11 detection, the Flathub ID corroborated by
  `meta.homepage`, and `fhs.launcherInits`). PPSSPP and OrcaSlicer keep
  the WARN `broad-grant` now that the broad grants of unconfirmed app IDs
  are withheld.
