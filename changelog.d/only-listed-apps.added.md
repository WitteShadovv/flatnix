- `security.flatnix.onlyListedApps` sandboxes only the apps you list, such as
  `apps.firefox.enable = true;`. Every other package stays the same as without
  flatnix and runs unsandboxed. `flatnix report` and `flatnix doctor` say how
  many those are ([docs](docs/configuration.md#sandbox-only-some-apps), #224).
