- A file in `binds` or `extraBinds` can lie in the private home of a tool or in
  `~/.var/app/<appId>`. After you removed such a bind, an empty file with mode
  0444 stayed there and the tool could not write it. The launcher now creates
  the file writable and removes it at the next launch that does not need it.
  Files that earlier versions left behind stay ([how to find
  them](docs/cli-sandbox.md#94-mount-points-on-the-host)).
