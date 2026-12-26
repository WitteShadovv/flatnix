- The report now has a `CHECK` for udev rules of a sandboxed package that start a
  program. They run it as root outside the sandbox if you put the package into
  `services.udev.packages`
  ([docs](docs/security-tradeoffs/05-what-stays-unsandboxed.md#58-system-units-boot-hooks-and-browser-hosts-of-a-sandboxed-package)).
- `report.txt` names the programs in a combined package that run outside the
  sandbox because their package has no app. They were only in `report.json`.
- A package on flatnix's own exclude list inside a combined package is now shown
  as `builtin-exclude`. It looked as if you had excluded it yourself.
- A file name with spaces, quotes or a backslash can no longer look like a line of
  the report.
- Some odd packages no longer stop the build with a Python error or keep it busy
  for a long time.
