- A helper sandbox that an app such as a Chromium browser starts below its own
  no longer leaves `flatnix-spawn` and `bwrap` running for ever when it fails to
  start or is killed. (spawn.md 5.8)
- A launch that is stopped in its very first moment, for example with Ctrl+C,
  no longer hangs in rare cases. (architecture.md 6.12)
