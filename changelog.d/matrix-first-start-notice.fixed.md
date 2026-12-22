- App matrix: flatnix-run's first-start notice is no longer counted as a
  launcher warning. Every matrix start is a first start, so the notice
  turned every PASS into WARN (`stderr` `flatnix-run`) and failed the
  `vm-app-matrix` fixture check.
