- `flatnix-permissions-diff` and the activation summary report an app
  whose ID changed while its package stayed as one record, `app ID changed
  from <old>`, instead of "removed" plus "new app". The record names both
  `~/.var/app` directories and the two ways to keep the data: pin the old
  ID with `apps.<name>.appId`, or copy it with the new
  `flatnix-migrate --from-app-id <old ID> <app>`. The JSON output has
  `idChanged`. This also covers the upgrade from 0.2 to 0.3. Since 0.3.0
  a match by the alias table alone no longer confirms an app ID, so such
  an app gets another ID and starts with an empty `~/.var/app/<new>`. Its
  old data is still in `~/.var/app/<old>`. The 0.3.0 notes did not say
  so ([docs/updates.md 3.3](docs/updates.md#33-when-an-apps-id-changes)).
