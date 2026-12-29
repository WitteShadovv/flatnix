- A helper sandbox that an app such as a Chromium browser starts below its own
  no longer leaves `flatnix-spawn` and `bwrap` running for ever when it fails to
  start or is killed. (spawn.md 5.8)
- In rare cases a launch hung, or the app started all the same, when it was
  stopped in its very first moment, for example with Ctrl+C. It now ends.
  (architecture.md 6.12)
