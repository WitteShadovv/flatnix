- **Broad Flathub grants need a confirmed app ID.** A package chose its
  Flathub identity, and with it that app's permissions, from strings it
  controls. flatnix now counts four signals of the package that can name a
  Flathub app, each once: its desktop or metainfo ID, its program names,
  its Nix package name and its `meta.homepage`. A match by the curated
  alias table now needs a second signal, like the matches by desktop and
  metainfo ID. A match that fewer than three signals name, and whose ID
  you did not set with `apps.<name>.appId`, keeps its Flathub permissions
  without the broad ones: `home`, `host`, `host-os`, `host-root`,
  `host-etc`, the whole `xdg-config`, `xdg-data`, `~/.config`, `~/.local`
  and `~/.local/share`, in any mode, and `--device=all`, which becomes
  `--device=dri`. The report marks such an app with
  `CHECK: app ID <id> not confirmed` and the line that confirms it; the
  manifest has `identitySignals`, `identityConfirmed` and
  `identityWithheld`
  ([docs/security-tradeoffs/04-identity-permissions-and-data.md 4.11](docs/security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it),
  [docs/configuration.md](docs/configuration.md#confirming-an-app-id)).
  **Migration:** build the report (`system.build.flatnixReport`, Home
  Manager: `home.flatnixReport`) and read its `CHECK: app ID ... not
  confirmed` lines. For each app that is the Flathub app it names and
  needs those grants, set the line the report gives, for example
  `security.flatnix.apps.example-editor.appId = "org.example.Editor";`;
  this restores the earlier permissions of that app. An app that an alias
  alone matched now gets the strict profile and
  `CHECK: possible Flathub match`; set its `appId` the same way.
