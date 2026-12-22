- The report has a section `CHECK: Sandboxed: desktop components`
  (`sandboxedComponents` in `report.json`) that lists each sandboxed
  desktop component with its evidence and the `exclude` entry that
  exempts it, and the build output names each one. `flatnix doctor` has a
  `desktop components` item that warns about them, and about components
  left unsandboxed by `desktopComponents = "unsandboxed"`
  ([Run flatnix doctor first](docs/troubleshooting.md#run-flatnix-doctor-first)).
