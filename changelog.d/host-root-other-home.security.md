- An app with `host-root` can no longer read the data of other apps below
  `/run/host/root` if `$HOME` is not your home directory in the user database.
  In 0.3.6 `~/.var/app` and `~/.var/cli` of that directory were visible there,
  and writable without `:ro`. You are affected only if you start apps with
  another `$HOME`.
