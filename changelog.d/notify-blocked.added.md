- `notifyBlocked` and `apps.<name>.notifyBlocked` (off by default): a
  desktop notification when the session bus proxy refuses an app a D-Bus
  name it may not own or may not see, with the Nix line that would grant
  it. flatnix never adds the line itself; host-escape names and portal
  names withheld by `dynamicLauncher` and `spawn`, and requests to own
  any portal name, get an explanation instead of a line. Once per name,
  at most five per launch and one every five seconds; off while
  `FLATNIX_LOG_DBUS` is set. See docs/configuration.md, "Notifications
  for refused D-Bus names".
