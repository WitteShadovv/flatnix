- The report marks every app that may talk to the Secret Service
  (`org.freedesktop.secrets`) or KWallet with
  `NOTE: Secret Service access (...): can read every password stored in
  your unlocked keyrings, not only its own (as under Flatpak)`, and an app
  that owns the name with `NOTE: provides the Secret Service`. The grant
  itself is unchanged (Flatpak applies it too); about 230 Flathub entries
  and 13 of the app matrix's 100 apps have it. The manifest records it as
  `secretService`, `flatnix info --show-permissions` adds a comment, and
  `docs/security-tradeoffs.md` 4.18 explains the access and the opt-out
  (`--no-talk-name=org.freedesktop.secrets`).
