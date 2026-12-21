- Audit mode, first version: `FLATNIX_AUDIT=1 <app>` records what the
  session bus proxy refused and, when the app exits, prints the
  `--talk-name` and `--own-name` lines that would have allowed it, as a
  snippet for `apps.<name>.permissions`. Host-escape names, portal names
  and portal backends are named with the reason and never offered as a
  line; an `--own-name` line for a name outside the app ID is marked
  `CHECK`; the report ends with a marker line, and the output says that it
  covers only what the run did. The app
  runs with the same sandbox; nothing is granted or written. Off by
  default. Files, the network and the system and accessibility buses are
  not recorded yet (docs/roadmap-v2.md 6.2).
