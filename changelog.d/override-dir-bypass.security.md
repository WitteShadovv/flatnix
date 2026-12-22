- Runtime overrides: a sandboxed app with read-write `home` or `xdg-data`
  could rename a parent of `$XDG_DATA_HOME/flatnix/overrides` and plant a
  fresh override file on the host. An app with a writable `host-root` (or
  `host`) could write it directly through `/run/host/root`. The launcher
  now binds every parent directory the sandbox can write over itself
  before the mask, so it cannot be renamed. It also masks the directory
  below `/run/host/root`. The same applies to Flatpak's user directory
  (which holds the portal permission store), `~/.var/app` and
  `~/.var/cli`. The launcher creates Flatpak's user directory,
  `~/.var/app` and `~/.var/cli` when a sandbox could otherwise create
  them. A cli `binds` entry of a parent of the override directory gets the
  same pins and mask as an `extraBinds` entry, and a cli project root at,
  in or above the override directory or Flatpak's user directory is
  refused. The override reader also refuses an override directory that
  group or others can write.
