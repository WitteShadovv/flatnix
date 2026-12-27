- CLI sandboxes: `binds` can show files and directories below `/etc`, such as
  the rules an administrator set for a tool in `/etc/<tool>`. Until now the
  tool ran without them. Such a bind is read-only, and only root may be able to
  change its files. flatnix knows no tools, so you add the bind yourself
  ([cli-sandbox.md](docs/cli-sandbox.md#rules-of-an-administrator)).
