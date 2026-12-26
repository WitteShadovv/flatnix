- Programs that a sandboxed package brings for a browser extension could start
  outside the sandbox. This happened if the package's native messaging host
  named a program of another package or `/bin/sh`, and a browser without a
  sandbox used it. Such hosts are now left out of the wrapper. If an extension
  needs one, install the host's package on its own. The security trade-offs show
  what to do if the program is part of the app's own package.
- A sandboxed package in `systemd.packages` could run its systemd generators
  and shutdown programs as root outside the sandbox, at boot and at shutdown.
  They are now left out of the wrapper. If you need one, take it from the
  original package.
- System units of a sandboxed package that start another package's program ran
  outside the sandbox, and the report did not say so. They still run there, so
  your services keep working, and the report now lists them. Links that enable
  such a unit and drop-ins for other units are left out. With
  `extraPackagesToWrap`, so are units that start the app by its bare name.
  [Security trade-offs 5.8](docs/security-tradeoffs/05-what-stays-unsandboxed.md#58-system-units-boot-hooks-and-browser-hosts-of-a-sandboxed-package)
  has the details.
- If you turn off the main app of a combined package with `enable = false`, the
  systemd user units of its helper packages no longer run outside the sandbox.
  They start in the sandbox of another app in the package.
