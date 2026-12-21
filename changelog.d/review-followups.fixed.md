- Tests: `test_bounded.py` checks that a command under `bounded.py` reads
  `/dev/null`, also when the test run's own stdin is at end of file, and
  that it does not hold the caller's pipes. `bounded.py` also kills
  processes forked while it kills the timed-out command, and a failing
  `alice_launch_ok` shows what runuser and the session wrapper wrote.
  vm-wayland's check that the sandboxed window is gone no longer passes
  when sway's tree is larger than a pipe's buffer and still lists the
  window.
