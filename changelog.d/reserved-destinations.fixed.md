- The launcher refuses the same `extraBinds` destinations as the build, such as
  `/run` and the runtime directory itself (architecture.md 6.11).
- `/run`, `/run/user` and the runtime directory as a whole are refused as `dest`
  of a CLI sandbox's `binds`, and the build says so for every `dest` that the
  launcher refuses (cli-sandbox.md 5.5).
