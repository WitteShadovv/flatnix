- A test that cannot run in the current environment now says so: it prints
  `SKIPPED <test>: <reason>` even in a plain `cargo test`, instead of passing
  silently, and `just hygiene` flags a test that returns early without
  that line (`scripts/check-test-skips.py`). The dry-run launch tests that need
  `FLATNIX_TEST_SECCOMP_FILTERS` fail instead of skipping under CI (`CI`
  set), with `FLATNIX_TEST_REQUIRE_SECCOMP_FILTERS` set, and in the flake's
  launcher build.
- The launcher's and the builder's size formatters (`memoryMax` as 2G,
  1536M) are tested against one shared list of cases
  (`tests/fixtures/size-format.json`).
- The weekly fuzz run deletes its older corpus cache entries and keeps the
  newest of each target and of the merged corpus.
