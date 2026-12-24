- **Breaking: one installed package per app ID, as in Flatpak.** Two
  packages whose sandboxes get one app ID in one list
  (`environment.systemPackages`, a user's `users.users.<name>.packages`
  with that user's Home Manager `home.packages`, or a standalone Home
  Manager's `home.packages`) used to share `~/.var/app/<appId>`, the
  portal permissions and the desktop file. On NixOS one of their profiles
  silently won the lookup by app ID in the system profile, and the app
  index recorded the ID as ambiguous, so `flatpak run <appId>` refused
  it. In Home Manager the profile failed to build on the colliding files
  without saying why. They now fail: the evaluation for an ID set with
  `apps.<name>.appId`, the build of the app index for an ID that flatnix
  found itself. The message names
  the packages and the `apps.<name>.appId` line that separates them. Two
  different builds of one app's package name, the usual sign of one app
  installed twice, fail the evaluation, before anything is built. The
  message names each build's store path and the `programs.<name>` option
  that installs one of them.
  Launcher entries that start an installed app under its identity,
  packages left unsandboxed and CLI sandboxes do not count, and the
  system's and a user's list may each hold the app
  ([docs/troubleshooting.md](docs/troubleshooting.md#two-packages-with-one-app-id),
  [docs/security-tradeoffs/04-identity-permissions-and-data.md 4.19](docs/security-tradeoffs/04-identity-permissions-and-data.md#419-one-package-per-app-id)).
  **Upgrading:** the case most configurations hit is
  `programs.firefox.enable = true` together with `pkgs.firefox` in
  `environment.systemPackages` (the same for `programs.steam` and any other
  `programs.<name>` option that installs a build of its own next to the
  plain package): the evaluation stops with `environment.systemPackages has
  more than one build of firefox`. Remove `pkgs.firefox` from the list, or
  set `programs.firefox.package` instead of listing another build. If the
  build stops with `the app ID <id> belongs to more
  than one installed package`, keep one of the packages, or add the line
  the message prints for the other, for example
  `security.flatnix.apps.example-editor-nightly.appId = "org.example.Editor.nightly";`.
  That package then starts with an empty `~/.var/app/<new ID>` and, with
  an ID that is not on Flathub, the strict profile: grant what it needs
  with `apps.<name>.permissions`, and copy what it needs from
  `~/.var/app/<id>`. Two packages with one package name, such as nixpkgs'
  `firefox` and `firefox-esr`, need one of them installed under a name of
  its own first: `(pkgs.firefox-esr // { pname = "firefox-esr"; })`. There
  is no setting that restores the old behaviour.
