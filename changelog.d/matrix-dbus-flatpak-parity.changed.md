- App matrix: a D-Bus call that the proxy refuses is a `dbus-denials`
  warning only when Flatpak's proxy would let it through under the app's
  Flathub permissions, that is, where flatnix is narrower than Flatpak.
  Each denial in `result.json` says what Flatpak's proxy would do
  (`flatpak`: `refuses`, `allows` or `unknown`), worked out from the
  app's Flathub bus policy and the rules Flatpak gives every app
  (`lib/data/flatpak-proxy-rules.json`), not from app names. The calls
  that Flatpak refuses as well, such as the accessibility bus's
  `org.a11y.Bus` properties, RealtimeKit or Mutter's idle monitor without
  a grant, are listed in the report for information. Applied to the logs
  of the weekly run of 2026-12-20, this turns 13 of its 28 `dbus-denials`
  WARNs into PASS. The sandbox does not change.
