- `report.json` now names every package inside a combined package that stays
  unsandboxed. One that had only an autostart entry was missing. `report.txt`
  has a line for such a package too. It names the system units, boot hooks and
  browser hosts that systemd or a browser can start from it. That includes the
  system units of a combined package's member that is a flatnix wrapper itself.
- A package with unusual bytes in a file name or a launch file no longer stops
  the build or the report. Line breaks and control characters in such names are
  escaped in the report.
- A package whose desktop entry names a store path that does not exist no
  longer stops the build.
- A KDE service menu of a sandboxed app no longer names the original program in
  `TryExec`.
