- Tests: `bounded.py`, its unit test and the app matrix's sandbox check
  treat a process in the dead state (`X`), which a process is in for a
  moment while its parent reaps it, as exited, as they treat a zombie.
  `test_bounded.py`'s late-fork test failed now and then when it read the
  killed process's state in that moment.
