- `flatnix-migrate` no longer stops with a traceback when a file name is
  not valid UTF-8. It shows such bytes and control characters as `\xe9`.
- `flatnix-migrate` accepts paths of apps that keep their whole home
  directory (`--persist=.`), such as Steam. It refuses a path below a
  `~/<x>` grant, because the app uses the host's directory there.
