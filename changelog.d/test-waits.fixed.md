- Tests: the VM tests' waits for a released instance lock, an exited
  process, a released D-Bus name, a stopped unit, a closed port, a
  background app gone from `flatpak ps` and a closed window no longer
  pass when the command that looks fails (an unreadable lock file, a bad
  `pgrep` pattern, no bus, no compositor socket): they wait for the
  answer that says it is gone. `just hygiene` flags `wait_until_fails`,
  which ends on any failure, unless a comment says why that is meant.
- Tests: Python unit test skips print a line `SKIPPED <test>: <reason>`
  (`scripts/pyunit.py`, which `just unit` runs every Python test file
  through), so CI's skip allow-list covers them as it covers the
  launcher's; the CI check fails on a unittest run whose skips print no
  such line. The development shell has the `brotli` module, so the alias
  checker's brotli test runs instead of skipping.
- Tests: `bounded.py`'s kill loop is tested with a real process forked
  after its first snapshot.
