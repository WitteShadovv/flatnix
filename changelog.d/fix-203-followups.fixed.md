- **Clearer report line for an unconfirmed app ID.** When the `CHECK: app
  ID <id> not confirmed` line withholds `--device=all`, it now says that
  `--device=all` became `--device=dri` and that game controllers and other
  input devices may stop working until the app ID is confirmed. For an app
  wrapped by a `flatnix.lib` call it names the function's argument as
  `the flatnix.lib.wrapPackage argument appId = "<id>";`.
  [docs/security-tradeoffs/04-identity-permissions-and-data.md 4.11](docs/security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)
  now lists the sensitive grants an unconfirmed match still keeps (input
  devices, the SSH and GPG agent sockets, credential paths, other apps'
  data, mounted drives) and says that an `apps."<appId>"` entry also
  applies to a package that poses as that app.
