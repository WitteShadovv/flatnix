- When the D-Bus proxy of a running app dies, the launcher now reports it
  on stderr and in the journal and removes the proxy's stale sockets. The
  app keeps running without bus access, as before and as under Flatpak; it
  never reaches the host's bus. `vm-process` kills the proxy of a running
  app and stress-tests 20 concurrent launches and 20 restarts for leaked
  proxies, sockets, instance records and directories.
