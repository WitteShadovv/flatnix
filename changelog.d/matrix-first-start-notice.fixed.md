- App matrix: flatnix-run's notice of a first start (the launch that
  creates `~/.var/app/<id>`) is no longer scanned as the app's stderr. It
  matched the `flatnix-run` signature and gave every app a WARN, the
  self-test's X11 fixture included.
