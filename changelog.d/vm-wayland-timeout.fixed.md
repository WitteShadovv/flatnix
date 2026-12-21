- vm-wayland no longer hangs until the test's global timeout when a launch
  does not return: every launch and Wayland client in the test runs with a
  time limit of 2 minutes (`alice_launch` in `tests/vm/helpers.py`, built on
  the new `tests/vm/bounded.py`), and a launch that exceeds it fails the
  test with the state and kernel stack of each of its processes before
  they are killed. Each try of the sway IPC waits has a time limit too.
