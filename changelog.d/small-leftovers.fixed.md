- `flatnix info --file-access` takes `/dev/shm` for a place that an app with
  `devices=shm` or `devices=all` can write, as the launch does. Before it could
  call a directory shared that a start refuses.
