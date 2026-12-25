- `flatpak run --command=<cmd> <appId>` (and any `flatnix-run` command line
  naming a program other than the app's main one) whose command exits
  non-zero right away no longer gets the launcher's start-failure advice,
  such as "needs X11 … `apps.<name>.x11 = "flatpak"`". Like a cli tool's,
  the chosen command's status is passed through without a launcher line.
  Crash signals (SIGSYS and the like) are still reported.
