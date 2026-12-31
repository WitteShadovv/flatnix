- If `extraBinds` or a `!path` grant covers a file, a directory or a device that
  every sandbox has, the helper sandboxes of the app no longer get it either.
  This is about apps such as Chromium browsers that start a sandbox below their
  own. (spawn.md 5.4)
