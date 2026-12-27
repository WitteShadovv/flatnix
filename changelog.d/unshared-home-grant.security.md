- A filesystem grant that the launcher does not share no longer counts as access
  to your whole home. Flatpak's directory, flatnix's override files and the data
  of other apps and cli tools stay protected as without this grant.
  `flatnix-run --file-access` reports the same. You are affected only if you
  grant a link that leads to your home and that the app could have made, or that
  goes through the Nix store like the links of Home Manager. This includes a link
  in the data that an app kept before Flathub renamed it. The app may not start
  now, or its other grants become read-only. If you made the link yourself, grant
  your home by name.
