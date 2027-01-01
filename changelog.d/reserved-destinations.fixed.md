- The launcher refuses the same `extraBinds` destinations as the build, such as
  `/run` and the runtime directory itself (architecture.md 6.11).
- `/run`, `/run/user` and the runtime directory as a whole are refused as `dest`
  of a CLI sandbox's `binds`. The build now stops at a `dest` that the launcher
  refuses, unless the entry is `optional` (cli-sandbox.md 5.5).
