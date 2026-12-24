- Launcher warnings (the raw Wayland socket, a grant not shared, and the
  others) also go to the systemd journal when stderr is neither a
  terminal nor the journal already, for apps started from a menu, a
  portal or autostart: `journalctl -t flatnix-run`.
