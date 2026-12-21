- The launcher's store expose tests no longer fail on a machine whose first
  `/nix/store` entry is a symlink: they pick a store path that is a
  directory or a regular file.
