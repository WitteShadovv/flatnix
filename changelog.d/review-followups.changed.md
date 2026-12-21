- Tests: `vm-host-services` states what its USB checks guard: each app is
  asked and recorded under its own app id. It checks that the two apps
  with the same `--usb` list have different ids, and that a refused app
  has no entry in the permission store, whatever the store's output
  format. The test's portal client gives up after a few
  `FinishAcquireDevices` calls that do not finish.
- CI's unit-test step fails when a test prints `SKIPPED` and is not on the
  allow-list `scripts/ci-allowed-skips`, when a `SKIPPED` line does not
  name its test, or when a test on it no longer skips, unless the entry is marked as depending on the runner
  (`scripts/check-ci-skips.py`). CONTRIBUTING.md says what
  `scripts/check-test-skips.py` flags and what it does not see.
- The weekly fuzz run's cleanup of old corpus cache entries warns instead
  of failing when one delete fails.
