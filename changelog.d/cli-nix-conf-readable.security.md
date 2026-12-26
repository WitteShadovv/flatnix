- CLI sandboxes with `allowNixDaemon` get a file of `/etc/nix` only if every
  user can also search the directories above it. A file linked from a private
  home directory no longer reaches the tool. If that file is your `nix.conf`,
  Nix inside runs without its settings, and the launcher says so at each
  launch. Keep it where every user can read it, or set `env.NIX_CONFIG`
  ([cli-sandbox.md](docs/cli-sandbox.md#the-hosts-nix-configuration)).
