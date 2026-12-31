- `flatnix info --file-access` takes `/dev/shm` for a place that an app with
  `devices=shm` or `devices=all` can write, as the launch does. Before it could
  call a directory shared that a start refuses.
- The launcher warns when it cannot create the directory of a `:create`
  permission, for example because its disk is not mounted, and says why. Before
  nothing was said, and what the app saved there was lost.
