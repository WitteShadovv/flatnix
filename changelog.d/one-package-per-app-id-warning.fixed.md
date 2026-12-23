- Two packages whose sandboxes get one app ID in one list
  (`environment.systemPackages`, a user's `users.users.<name>.packages`
  with that user's Home Manager `home.packages`, or a standalone Home
  Manager's `home.packages`) share `~/.var/app/<appId>`, the portal
  permissions and the desktop file, and on NixOS one of their profiles
  silently wins the lookup by app ID. flatnix now warns about it: at
  evaluation for an ID set with `apps.<name>.appId`, on activation for an
  ID that flatnix found itself. The warning names the packages and the
  `apps.<name>.appId` line that separates them
  ([docs/troubleshooting.md](docs/troubleshooting.md#two-packages-with-one-app-id),
  [docs/security-tradeoffs/04-identity-permissions-and-data.md 4.19](docs/security-tradeoffs/04-identity-permissions-and-data.md#419-one-package-per-app-id)).
  **flatnix 0.4 makes this an error**: such a configuration will no longer
  build. Keep one of the packages (an app listed twice, for example by
  `programs.firefox.enable` and again in `environment.systemPackages`, is
  the common case), or add the line the warning prints for the other.
