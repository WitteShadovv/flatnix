- `report.json` now names every package inside a combined package that stays
  unsandboxed. One that had only an autostart entry was missing. `report.txt`
  has a line for such a package too. It names the system units, boot hooks and
  browser hosts that systemd or a browser can start from it.
- A KDE service menu of a sandboxed app no longer names the original program in
  `TryExec`.
