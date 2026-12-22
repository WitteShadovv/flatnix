- `cli.<name>.networkMode` (`"no-loopback"` or `"no-lan"`, with
  `network = true`; off by default): a cli sandbox, such as a coding
  agent, gets a private network namespace through `pasta`, the code path
  of `apps.<name>.network`, so it no longer reaches services on the
  host's loopback and, with `"no-lan"`, the home network. The report
  shows the mode (`network (no-lan)`).
