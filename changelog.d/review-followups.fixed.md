- Tests: `test_bounded.py` checks that a command under `bounded.py` reads
  `/dev/null`, also when the test run's own stdin is at end of file, and
  that it does not hold the caller's pipes. `bounded.py` also kills
  processes forked while it kills the timed-out command, and a failing
  `alice_launch_ok` shows what runuser and the session wrapper wrote.
  vm-wayland's checks for the sandboxed window match sway's tree in a
  variable instead of piping it to `grep -q`, so they would stay correct
  in a shell with `pipefail` set, where SIGPIPE on a tree larger than a
  pipe's buffer would turn the "window gone" check into a pass.
