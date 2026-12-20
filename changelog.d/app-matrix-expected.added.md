- App matrix: `tests/apps/expected.json` records the expected verdict of
  each app, with a reason category (not flatnix, the test environment, or
  a known issue with a link) for every FAIL and SKIP;
  `scripts/app-matrix report --expected` fails on a worse verdict (always
  on a new security FAIL) and lists the better ones. A new daily workflow
  runs the matrix against the head of nixos-unstable and compares it with
  the file; the weekly run stays on the locked nixpkgs.
