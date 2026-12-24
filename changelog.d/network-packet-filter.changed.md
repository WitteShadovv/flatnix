- The `no-loopback` and `no-lan` network modes (`apps.<name>.network`,
  `cli.<name>.networkMode`) enforce their addresses with an nf_tables packet
  filter in the app's network namespace, in addition to the routing rules.
  Both modes now need nf_tables in the kernel, which NixOS's kernels have;
  an app with either mode does not start without it
  ([docs/troubleshooting.md](docs/troubleshooting.md#network-control)).
