- `flatnix-migrate` removes the file it could not finish, for example when the
  disk is full. The message now names the file with its path. Before, a cut-off
  file or a `.flatnix-migrate-*` file stayed behind.
