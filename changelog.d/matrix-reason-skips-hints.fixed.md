- App matrix: the FAIL reason of a failed start quotes the app's own
  error again. flatnix-run's lines after a failed start (its guess at the
  cause and the path of its log) are no longer scanned as app output: the
  guess quotes `cannot open display`, so it raised a `no-display` warning
  and became the reason, hiding errors such as Warehouse's
  `ModuleNotFoundError`. The stderr part of the reason is now its last
  240 characters, so the final error line survives the report's cut.
  Context lines (`bwrap:`, `flatnix-run:`, no display, SDL) no longer
  replace that tail: the ones it does not already show come first, cut
  to 100 characters, and the app's last error line still ends the
  reason. The
  `flatnix-run` signature also matches the launcher's lines that carry
  the app ID (`flatnix-run[<id>]:`); before, it matched only lines
  printed before the ID was known.
- Docs: "When the nixpkgs package itself fails" in docs/apps.md: how to
  tell a broken nixpkgs package from a flatnix failure, and the two
  tested apps in that state (Warehouse, chiaki-ng).
