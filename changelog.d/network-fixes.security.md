- `no-lan` now also refuses every network the host's interfaces are on
  at launch, from the kernel's address list: the global IPv6 prefix of
  the home network (usually a `/64`, where devices have public IPv6
  addresses no fixed range names) and IPv4 subnets outside the private
  ranges. Prefixes shorter than `/8` (IPv4) or `/32` (IPv6) are left
  out; networks the host joins after the launch (a VPN) are not covered
  until the next launch.
- The launch error of a failed untrusted Nix daemon proxy (`allowNixDaemon`)
  no longer suggests `nixDaemonTrust = "inherit"`, which is
  root-equivalent for a user in `trusted-users`; it says what to check
  instead (the host's `nix-daemon`, bubblewrap's namespaces,
  `FLATNIX_DEBUG=1`). The build-time probe error no longer suggests it
  either.
