- The `no-lan` and `no-loopback` network modes (`apps.<name>.network`,
  `cli.<name>.networkMode`) did not hold against an app that tried to get
  past them: it could reach addresses the mode refuses, on the LAN
  (`no-lan`) or of the host itself (both modes). Only apps and CLI
  sandboxes with one of these modes are affected, in 0.1.0 to 0.3.3; they
  are off by default. An nf_tables packet filter in the app's network
  namespace now enforces the addresses, in addition to the routing rules.
  **Both modes now need nf_tables in the kernel**, which NixOS's kernels
  have: an app with either mode does not start without it
  ([docs/troubleshooting.md](docs/troubleshooting.md#network-control)).
